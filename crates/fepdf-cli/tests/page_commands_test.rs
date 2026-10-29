//! The page subcommands and `edit apply`, run as a reader runs them (ROADMAP AD-1).
//!
//! Each test starts the debug binary on a document built by hand, so it needs no file
//! the repository does not hold and runs on CI, and reads what was saved back through
//! the facade. A subcommand that parsed and saved but built the wrong operation passes
//! `cli_smoke.sh`; it does not pass these.

use fepdf::PdfDocument;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Three 200pt pages saying `PAGE1`, `PAGE2` and `PAGE3`.
fn three_pages() -> Vec<u8> {
    let mut bodies = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_string(),
    ];
    for n in 1..=3 {
        bodies.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {} 0 R \
             /Resources << /Font << /F1 9 0 R >> >> >>",
            n + 5
        ));
    }
    for n in 1..=3 {
        let content = format!("BT /F1 24 Tf 20 100 Td (PAGE{n}) Tj ET");
        bodies.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    bodies.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());
    fepdf_fixtures::assemble(&bodies)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("the last run's scratch removed");
        }
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("written");
        path
    }

    fn out(&self) -> PathBuf {
        self.0.join("out.pdf")
    }
}

/// Runs `fepdf edit <args>`, and fails the test with what it said if it failed.
fn edit(args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_fepdf"))
        .arg("edit")
        .args(args)
        .output()
        .expect("the binary starts");
    assert!(
        output.status.success(),
        "fepdf edit {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The same, expecting a refusal; answers what it said.
fn refused(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fepdf"))
        .arg("edit")
        .args(args)
        .output()
        .expect("the binary starts");
    assert!(!output.status.success(), "fepdf edit {args:?} succeeded");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Each page's text, trimmed, in order.
fn pages_of(path: &Path) -> Vec<String> {
    let doc = PdfDocument::open(std::fs::read(path).expect("saved").into()).expect("it opens");
    let count = doc.page_count().expect("pages");
    (0..count).map(|i| doc.extract_text(i).expect("text").trim().to_owned()).collect()
}

fn s(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

#[test]
fn remove_takes_out_the_pages_named() {
    let dir = Scratch::new("remove");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["remove", s(&input), "-o", s(&dir.out()), "--pages", "1,3"]);
    assert_eq!(pages_of(&dir.out()), ["PAGE2"]);
}

#[test]
fn move_puts_pages_before_another_and_keeps_their_order() {
    let dir = Scratch::new("move");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["move", s(&input), "-o", s(&dir.out()), "--pages", "2-3", "--before", "1"]);
    assert_eq!(pages_of(&dir.out()), ["PAGE2", "PAGE3", "PAGE1"]);
}

#[test]
fn duplicate_puts_each_copy_after_its_original() {
    let dir = Scratch::new("duplicate");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["duplicate", s(&input), "-o", s(&dir.out()), "--pages", "2"]);
    assert_eq!(pages_of(&dir.out()), ["PAGE1", "PAGE2", "PAGE2", "PAGE3"]);
}

#[test]
fn insert_puts_another_files_pages_before_the_one_named() {
    let dir = Scratch::new("insert");
    let input = dir.file("in.pdf", &three_pages());
    let other = dir.file("other.pdf", &three_pages());
    edit(&["insert", s(&input), "-o", s(&dir.out()), "--from", s(&other), "--before", "2"]);
    let pages = pages_of(&dir.out());
    assert_eq!(pages, ["PAGE1", "PAGE1", "PAGE2", "PAGE3", "PAGE2", "PAGE3"]);
}

#[test]
fn combine_puts_pages_side_by_side() {
    let dir = Scratch::new("combine");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["combine", s(&input), "-o", s(&dir.out()), "--grid", "2x1"]);
    let pages = pages_of(&dir.out());
    assert_eq!(pages.len(), 2, "three pages, two to a sheet: {pages:?}");
    assert!(pages[0].contains("PAGE1") && pages[0].contains("PAGE2"), "{pages:?}");
}

#[test]
fn split_page_cuts_one_page_by_its_grid() {
    let dir = Scratch::new("split_page");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["split-page", s(&input), "-o", s(&dir.out()), "--page", "1", "--grid", "1x2"]);
    assert_eq!(pages_of(&dir.out()).len(), 4);
}

#[test]
fn crop_with_remove_outside_takes_out_what_it_cuts() {
    let dir = Scratch::new("crop");
    let input = dir.file("in.pdf", &three_pages());
    // The text sits at y=100; keep only the top quarter.
    let args = ["--pages", "1", "--keep", "0,150,200,200", "--remove-outside"];
    edit(&[&["crop", s(&input), "-o", s(&dir.out())][..], &args[..]].concat());
    assert_eq!(pages_of(&dir.out()), ["", "PAGE2", "PAGE3"]);
}

#[test]
fn resize_puts_the_pages_on_the_sheet_named() {
    let dir = Scratch::new("resize");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["resize", s(&input), "-o", s(&dir.out()), "--sheet", "A5"]);
    let doc = PdfDocument::open(std::fs::read(dir.out()).expect("saved").into()).expect("opens");
    let (w, h) = doc.get_page_size(0).expect("a size");
    assert_eq!((w.round(), h.round()), (420.0, 595.0));
    assert_eq!(doc.extract_text(0).expect("text").trim(), "PAGE1", "what it draws stays");
}

#[test]
fn decorate_writes_its_text_on_each_page() {
    let dir = Scratch::new("decorate");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["decorate", s(&input), "-o", s(&dir.out()), "--text", "DRAFT", "--pages", "2"]);
    let pages = pages_of(&dir.out());
    assert!(!pages[0].contains("DRAFT") && pages[1].contains("DRAFT"), "{pages:?}");
}

#[test]
fn redact_removes_the_text_under_its_region() {
    let dir = Scratch::new("redact");
    let input = dir.file("in.pdf", &three_pages());
    edit(&["redact", s(&input), "-o", s(&dir.out()), "--page", "2", "--region", "0,80,200,140"]);
    assert_eq!(pages_of(&dir.out()), ["PAGE1", "", "PAGE3"]);
}

#[test]
fn fill_sets_a_field_and_runs_the_calculations_that_read_it() {
    use fepdf_fixtures::{FormField, acroform};
    let dir = Scratch::new("fill");
    let form = acroform(
        &[
            FormField::new("a", "1"),
            FormField::new("twice", "0")
                .calculating(r"event.value = 2 * this.getField\('a'\).value;"),
        ],
        &[1],
    );
    let input = dir.file("in.pdf", &form);
    edit(&["fill", s(&input), "-o", s(&dir.out()), "--text", "a=21"]);
    let doc = PdfDocument::open(std::fs::read(dir.out()).expect("saved").into()).expect("opens");
    let values = doc.export_xfdf_form().expect("xfdf");
    assert!(values.contains("21"), "the value set: {values}");
    assert!(values.contains("42"), "the calculation ran: {values}");
}

/// `--no-scripts` writes the value and leaves the document's code unrun (ROADMAP AE-8e).
#[test]
fn fill_with_no_scripts_leaves_the_calculation_unrun() {
    use fepdf_fixtures::{FormField, acroform};
    let dir = Scratch::new("fill_no_scripts");
    let form = acroform(
        &[
            FormField::new("a", "1"),
            FormField::new("twice", "0")
                .calculating(r"event.value = 2 * this.getField\('a'\).value;"),
        ],
        &[1],
    );
    let input = dir.file("in.pdf", &form);
    edit(&["fill", s(&input), "-o", s(&dir.out()), "--text", "a=21", "--no-scripts"]);
    let doc = PdfDocument::open(std::fs::read(dir.out()).expect("saved").into()).expect("opens");
    let values = doc.export_xfdf_form().expect("xfdf");
    assert!(values.contains("21"), "the value set: {values}");
    assert!(!values.contains("42"), "the calculation ran anyway: {values}");
}

#[test]
fn apply_takes_any_operation_as_json() {
    let dir = Scratch::new("apply");
    let input = dir.file("in.pdf", &three_pages());
    let ops = r#"[{"RemovePages": {"Indices": [0]}}, {"Reorder": {"from": 1, "to": 0}}]"#;
    edit(&["apply", s(&input), "-o", s(&dir.out()), "--op", ops]);
    assert_eq!(pages_of(&dir.out()), ["PAGE3", "PAGE2"]);
}

#[test]
fn flatten_bakes_a_field_into_the_page_and_removes_it() {
    use fepdf_fixtures::{FormField, acroform};
    let dir = Scratch::new("flatten");
    let form = acroform(&[FormField::new("signer", "Yamada")], &[1]);
    let input = dir.file("in.pdf", &form);
    edit(&["flatten", s(&input), "-o", s(&dir.out())]);
    let doc = PdfDocument::open(std::fs::read(dir.out()).expect("saved").into()).expect("opens");
    assert_eq!(fepdf::form_of(doc.inner()).fields, 0);
    assert!(doc.extract_text(0).expect("text").contains("Yamada"));
}

#[test]
fn a_page_that_is_not_there_is_refused_and_nothing_is_written() {
    let dir = Scratch::new("refused");
    let input = dir.file("in.pdf", &three_pages());
    let why = refused(&["remove", s(&input), "-o", s(&dir.out()), "--pages", "4"]);
    assert!(why.contains("no page 4"), "{why}");
    assert!(!dir.out().exists(), "a refusal writes nothing");
}
