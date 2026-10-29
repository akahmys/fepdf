//! `fepdf edit apply`: any operation, as JSON (ROADMAP AD-1a).
//!
//! **The serialised form is the one `fepdf-mcp`'s `apply_operation` takes**, so the
//! vocabulary has one spelling whichever frontend a caller reaches it through, and every
//! variant is reachable from the command line without a subcommand of its own. A named
//! subcommand is a shortcut to one of these, never a second implementation (Rule D).

use anyhow::{Context, Result, bail};
use fepdf::{Operation, PdfDocument};
use fepdf_script::{DocumentHandle, ScriptEnvironment, run_calculations};
use std::path::PathBuf;

use crate::args::{IngestArgs, SaveArgs};
use crate::formatters::save_reporting_permissions;

/// What `edit apply` was given: operations inline, or a file of them.
pub struct ApplyArgs {
    pub input: PathBuf,
    pub output: PathBuf,
    pub ops: Vec<String>,
    pub ops_file: Option<PathBuf>,
    pub run_scripts: bool,
    pub ingest: IngestArgs,
    pub save: SaveArgs,
}

pub fn handle_apply(args: ApplyArgs) -> Result<()> {
    let ApplyArgs { input, output, ops, ops_file, run_scripts, ingest, save } = args;
    let operations = operations_from(&ops, ops_file.as_ref())?;
    println!("fepdf apply: {} operation(s) to {}", operations.len(), input.display());

    let data =
        std::fs::read(&input).with_context(|| format!("Failed to read {}", input.display()))?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let handle = apply_all(doc, operations, run_scripts)?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    handle.with(|d| save_reporting_permissions(d, &output, &save_options))?;
    println!("SUCCESS: saved to {}", output.display());
    Ok(())
}

/// The operations named by `--op` and `--ops-file`, in that order. Each value is one
/// operation or an array of them.
pub fn operations_from(ops: &[String], ops_file: Option<&PathBuf>) -> Result<Vec<Operation>> {
    let mut texts: Vec<(String, String)> = ops
        .iter()
        .enumerate()
        .map(|(i, text)| (format!("--op #{}", i + 1), text.clone()))
        .collect();
    if let Some(path) = ops_file {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        texts.push((path.display().to_string(), text));
    }
    if texts.is_empty() {
        bail!("no operation given: name one with --op or a file of them with --ops-file");
    }
    let mut operations = Vec::new();
    for (whence, text) in texts {
        operations.extend(parse_operations(&text).with_context(|| format!("in {whence}"))?);
    }
    Ok(operations)
}

/// One operation, or a JSON array of them.
fn parse_operations(text: &str) -> Result<Vec<Operation>> {
    if text.trim_start().starts_with('[') {
        return serde_json::from_str(text).context("not a JSON array of operations");
    }
    let one: Operation = serde_json::from_str(text).context("not an operation")?;
    Ok(vec![one])
}

/// Applies each in turn. One that fails stops the rest, and the document keeps what the
/// ones before it did — `apply` puts a failed operation back whole (ADR-0110), so nothing
/// is left half-done. A field's value changing runs the form's calculations once, after
/// all of them, as `fepdf-mcp` and the window do.
///
/// **Unless `run_scripts` is false** (`--no-scripts`, ROADMAP AE-8e): the scripts are the
/// document's code, and a caller who did not write the file can decline to run it. Then
/// nothing is declared, and the engine records the 12.6.3 violation naming the fields
/// left stale. Here they run by default, since the person at the command line chose the
/// file; `fepdf-mcp`, driven by a model reading documents, runs them only when asked.
pub fn apply_all(
    doc: PdfDocument,
    operations: Vec<Operation>,
    run_scripts: bool,
) -> Result<DocumentHandle> {
    let changes_a_field = run_scripts
        && operations.iter().any(|op| matches!(op, Operation::SetFormFieldValue { .. }));
    if changes_a_field {
        doc.inner().declare_script_processor();
    }
    let handle = DocumentHandle::new(doc);
    let count = operations.len();
    for (i, op) in operations.into_iter().enumerate() {
        handle.with_mut(|d| d.apply(op)).map_err(|e| {
            anyhow::anyhow!(
                "operation {} of {count} failed, and nothing after it ran: {e:?}",
                i + 1
            )
        })?;
    }
    if changes_a_field && let Err(why) = run_calculations(&handle, &ScriptEnvironment::default()) {
        handle.with(|d| {
            d.inner().record(fepdf::Decision::violation(
                "12.6.3",
                format!("the form's calculation order did not complete: {why:?}"),
                "wrote the value and could not finish the scripts; fields computed from it \
                 may be stale",
            ));
        });
    }
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_operation_and_an_array_both_read() {
        let one = parse_operations(r#""Retag""#).expect("a unit variant");
        assert_eq!(one, vec![Operation::Retag]);
        let two = parse_operations(r#"["Retag", "Retag"]"#).expect("an array");
        assert_eq!(two.len(), 2);
    }

    #[test]
    fn an_unknown_operation_is_refused_by_name() {
        let why = format!("{:?}", parse_operations(r#"{"NoSuchThing": {}}"#).unwrap_err());
        assert!(why.contains("NoSuchThing"), "the refusal names it: {why}");
    }

    /// **Every variant is reachable from here, measured rather than assumed.** serde's
    /// refusal of an unknown name lists every name it accepts; that list is compared with
    /// the enum as its source declares it, so a variant skipped by serde, or a vocabulary
    /// the CLI no longer reads, fails here (ROADMAP AD-1a).
    #[test]
    fn every_variant_of_the_vocabulary_is_a_name_apply_accepts() {
        let source = include_str!("../../../fepdf-doc/src/operation.rs");
        let body = source
            .split("pub enum Operation {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("the enum");
        let mut declared: Vec<&str> = body
            .lines()
            .filter_map(|line| line.strip_prefix("    "))
            .filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()))
            .map(|line| line.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or(""))
            .collect();
        declared.sort_unstable();

        let why = format!("{:?}", parse_operations(r#"{"?": {}}"#).unwrap_err());
        let list = why.split("expected one of ").nth(1).expect("serde lists the names");
        let mut accepted: Vec<&str> =
            list.split(", ").map(|name| name.split('`').nth(1).unwrap_or("")).collect();
        accepted.sort_unstable();

        assert!(declared.len() > 50, "read the enum: {declared:?}");
        assert_eq!(accepted, declared, "what edit apply accepts is the whole vocabulary");
    }

    #[test]
    fn nothing_given_is_refused() {
        assert!(operations_from(&[], None).is_err());
    }

    #[test]
    fn inline_operations_keep_their_order() {
        let ops = vec![r#""Retag""#.to_owned(), r#"["Retag", "Retag"]"#.to_owned()];
        assert_eq!(operations_from(&ops, None).expect("three").len(), 3);
    }
}
