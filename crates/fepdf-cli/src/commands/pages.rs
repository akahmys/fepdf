//! The page work a reader types by name (ROADMAP AD-1b).
//!
//! **Each subcommand only builds operations.** Opening, applying and saving are one path,
//! the one `edit apply` takes, so a named subcommand is a shortcut to the vocabulary and
//! never a second implementation of it (Rule D). Pages are counted from 1 here, as a
//! reader counts them, and from 0 in the operations.

use anyhow::{Context, Result, bail};
use fepdf::{Operation, PageSelection, PdfDocument};

use crate::args::{EditIo, PageEdit};
use crate::commands::apply::apply_all;
use crate::formatters::save_reporting_permissions;
use crate::util::parse_page_range;

/// Opens `io.input`, applies what `build` makes of it, and saves to `io.output`.
fn edit_with(
    io: EditIo,
    verb: &str,
    build: impl FnOnce(usize) -> Result<Vec<Operation>>,
) -> Result<()> {
    edit_running(io, verb, true, build)
}

/// [`edit_with`], running the form's scripts after a field changes when `run_scripts` says
/// to.
fn edit_running(
    io: EditIo,
    verb: &str,
    run_scripts: bool,
    build: impl FnOnce(usize) -> Result<Vec<Operation>>,
) -> Result<()> {
    let EditIo { input, output, ingest, save } = io;
    let data =
        std::fs::read(&input).with_context(|| format!("Failed to read {}", input.display()))?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let page_count = doc.page_count().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let operations = build(page_count)?;
    let handle = apply_all(doc, operations, run_scripts)?;
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    handle.with(|d| save_reporting_permissions(d, &output, &save_options))?;
    println!("SUCCESS: {verb} {} -> {}", input.display(), output.display());
    Ok(())
}

pub fn handle(edit: PageEdit) -> Result<()> {
    match edit {
        PageEdit::Remove { io, pages } => edit_with(io, "removed pages from", |count| {
            Ok(vec![Operation::RemovePages(selection(pages.as_ref(), count)?)])
        }),
        PageEdit::Move { io, pages, before } => edit_with(io, "moved pages in", |count| {
            let sources = parse_page_range(&pages, count)?;
            Ok(vec![Operation::ReorderBatch { sources, target: page_or_end(before, count)? }])
        }),
        PageEdit::Duplicate { io, pages } => edit_with(io, "duplicated pages in", |count| {
            Ok(vec![Operation::DuplicatePages(selection(pages.as_ref(), count)?)])
        }),
        PageEdit::Insert { io, from, before } => {
            edit_with(io, "inserted pages into", |count| insertion(&from, before, count))
        }
        PageEdit::Crop { io, pages, keep, remove_outside } => {
            edit_with(io, "cropped", |count| crop(pages.as_ref(), &keep, remove_outside, count))
        }
        PageEdit::Resize { io, pages, sheet, scale } => edit_with(io, "resized", |count| {
            resize(pages.as_ref(), sheet.as_deref(), &scale, count)
        }),
        PageEdit::SplitPage { io, page, grid } => edit_with(io, "split a page of", |count| {
            let (columns, rows) = grid_of(&grid)?;
            let into = fepdf::PageDivision::Grid { columns, rows };
            Ok(vec![Operation::SplitPage { page: one_page(page, count)?, into }])
        }),
        PageEdit::Combine { io, pages, grid, sheet } => edit_with(io, "combined", |count| {
            combine(pages.as_ref(), &grid, sheet.as_deref(), count)
        }),
        PageEdit::Redact { io, page, regions, marked } => {
            edit_with(io, "redacted", |count| redactions(page, &regions, marked.as_deref(), count))
        }
        PageEdit::Decorate { io, pages, text, position } => edit_with(io, "decorated", |count| {
            let (pages, position) = (selection(pages.as_ref(), count)?, position_named(&position)?);
            Ok(vec![Operation::AddPageDecoration { pages, text, position, layer: None }])
        }),
        PageEdit::Fill { io, text, choose, check, uncheck, no_scripts } => {
            edit_running(io, "filled", !no_scripts, |_| fills(&text, &choose, &check, &uncheck))
        }
        PageEdit::Flatten { io, pages } => edit_with(io, "flattened", |count| {
            Ok(vec![Operation::Flatten(selection(pages.as_ref(), count)?)])
        }),
    }
}

fn insertion(
    from: &std::path::Path,
    before: Option<usize>,
    count: usize,
) -> Result<Vec<Operation>> {
    let source =
        std::fs::read(from).with_context(|| format!("Failed to read {}", from.display()))?;
    Ok(vec![Operation::InsertFrom { source, at: page_or_end(before, count)? }])
}

fn crop(pages: Option<&String>, keep: &str, remove: bool, count: usize) -> Result<Vec<Operation>> {
    let outside =
        if remove { fepdf::WhatFallsOutside::Goes } else { fepdf::WhatFallsOutside::Stays };
    let region = fepdf::CropRegion { keep: rect(keep)?, outside };
    Ok(vec![Operation::CropPages(selection(pages, count)?, region)])
}

fn resize(
    pages: Option<&String>,
    sheet: Option<&str>,
    scale: &str,
    count: usize,
) -> Result<Vec<Operation>> {
    let resize = fepdf::PageResize {
        sheet: sheet.map(sheet_named).transpose()?,
        scale: content_scale(scale)?,
        offset: (0.0, 0.0),
    };
    Ok(vec![Operation::ResizePages(selection(pages, count)?, resize)])
}

fn combine(
    pages: Option<&String>,
    grid: &str,
    sheet: Option<&str>,
    count: usize,
) -> Result<Vec<Operation>> {
    let (columns, rows) = grid_of(grid)?;
    let sheet = sheet.map(sheet_named).transpose()?;
    let arrangement = fepdf::PageArrangement { sheet, columns, rows };
    Ok(vec![Operation::CombinePages(selection(pages, count)?, arrangement)])
}

/// `--pages`, or every page when it is not given.
fn selection(pages: Option<&String>, count: usize) -> Result<PageSelection> {
    match pages {
        None => Ok(PageSelection::All),
        Some(text) => Ok(PageSelection::Indices(parse_page_range(text, count)?)),
    }
}

/// A page counted from 1, as an index.
fn one_page(page: usize, count: usize) -> Result<usize> {
    if page == 0 || page > count {
        bail!("there is no page {page}: the document has {count}");
    }
    Ok(page - 1)
}

/// Where to insert: before page `n`, or after the last page when none is given.
fn page_or_end(before: Option<usize>, count: usize) -> Result<usize> {
    before.map_or(Ok(count), |n| one_page(n, count))
}

/// `l,b,r,t` in page points.
fn rect(text: &str) -> Result<(f64, f64, f64, f64)> {
    let numbers: Vec<f64> = text
        .split(',')
        .map(|n| n.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("{text:?} is not four numbers, left,bottom,right,top"))?;
    match numbers.as_slice() {
        [l, b, r, t] if l < r && b < t => Ok((*l, *b, *r, *t)),
        [_, _, _, _] => bail!("{text:?} has no area: left must be below right, bottom below top"),
        _ => bail!("{text:?} is not four numbers, left,bottom,right,top"),
    }
}

/// `CxR`, such as `2x1` for two pages side by side.
fn grid_of(text: &str) -> Result<(usize, usize)> {
    let parsed = text.split_once(['x', 'X']).and_then(|(c, r)| {
        Some((c.trim().parse::<usize>().ok()?, r.trim().parse::<usize>().ok()?))
    });
    match parsed {
        Some((c, r)) if c > 0 && r > 0 => Ok((c, r)),
        _ => bail!("{text:?} is not a grid such as 2x1: columns, an x, rows"),
    }
}

fn sheet_named(name: &str) -> Result<(f64, f64)> {
    fepdf::PageResize::sheet(name).ok_or_else(|| {
        let known: Vec<&str> = fepdf::PageResize::SHEETS.iter().map(|(n, _)| *n).collect();
        anyhow::anyhow!("no sheet is called {name:?}; the sheets are {}", known.join(", "))
    })
}

fn content_scale(text: &str) -> Result<fepdf::ContentScale> {
    match text {
        "keep" => Ok(fepdf::ContentScale::Keep),
        "fit" => Ok(fepdf::ContentScale::Fit),
        "fill" => Ok(fepdf::ContentScale::Fill),
        other => match other.parse::<f64>() {
            Ok(factor) if factor > 0.0 => Ok(fepdf::ContentScale::By(factor)),
            _ => bail!("{other:?} is not keep, fit, fill or a positive factor"),
        },
    }
}

fn position_named(text: &str) -> Result<fepdf::DecorationPosition> {
    use fepdf::DecorationPosition as P;
    Ok(match text {
        "top-left" => P::TopLeft,
        "top-center" => P::TopCenter,
        "top-right" => P::TopRight,
        "bottom-left" => P::BottomLeft,
        "bottom-center" => P::BottomCenter,
        "bottom-right" => P::BottomRight,
        other => bail!(
            "{other:?} is not a position: top-left, top-center, top-right, bottom-left, \
             bottom-center or bottom-right"
        ),
    })
}

/// Areas blacked out on one page, or the redaction annotations already marked applied.
fn redactions(
    page: Option<usize>,
    regions: &[String],
    marked: Option<&str>,
    count: usize,
) -> Result<Vec<Operation>> {
    match (page, regions.is_empty(), marked) {
        (Some(page), false, None) => {
            let regions = regions.iter().map(|r| rect(r)).collect::<Result<Vec<_>>>()?;
            let page = one_page(page, count)?;
            Ok(vec![Operation::Redact(fepdf::Redaction { page, regions, fill: None })])
        }
        (None, true, Some(pages)) => {
            let selection = if pages == "all" {
                PageSelection::All
            } else {
                PageSelection::Indices(parse_page_range(pages, count)?)
            };
            Ok(vec![Operation::ApplyRedactAnnotations(selection)])
        }
        _ => bail!(
            "say what to redact: --page with one or more --region, or --marked PAGES to apply \
             the redaction annotations a document already carries"
        ),
    }
}

/// `NAME=VALUE` pairs and names, as field values.
fn fills(
    text: &[String],
    choose: &[String],
    check: &[String],
    uncheck: &[String],
) -> Result<Vec<Operation>> {
    let pair = |entry: &String| -> Result<(String, String)> {
        entry
            .split_once('=')
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .ok_or_else(|| anyhow::anyhow!("{entry:?} is not NAME=VALUE"))
    };
    let set = |name: String, value: fepdf::FormValue| {
        Operation::SetFormFieldValue(fepdf::FormFieldSpec { name, value })
    };
    let mut operations = Vec::new();
    for entry in text {
        let (name, value) = pair(entry)?;
        operations.push(set(name, fepdf::FormValue::Text(value)));
    }
    for entry in choose {
        let (name, value) = pair(entry)?;
        operations.push(set(name, fepdf::FormValue::Choice(value)));
    }
    for name in check {
        operations.push(set(name.clone(), fepdf::FormValue::Boolean(true)));
    }
    for name in uncheck {
        operations.push(set(name.clone(), fepdf::FormValue::Boolean(false)));
    }
    if operations.is_empty() {
        bail!("no field named: give --text NAME=VALUE, --choose NAME=VALUE, --check or --uncheck");
    }
    Ok(operations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_without_area_is_refused() {
        assert!(rect("0,0,100,50").is_ok());
        for bad in ["100,0,0,50", "0,50,100,0", "1,2,3", "a,b,c,d"] {
            assert!(rect(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_grid_reads_columns_then_rows() {
        assert_eq!(grid_of("2x1").expect("two by one"), (2, 1));
        assert!(grid_of("0x2").is_err());
        assert!(grid_of("2").is_err());
    }

    #[test]
    fn insertion_defaults_to_after_the_last_page() {
        assert_eq!(page_or_end(None, 4).expect("the end"), 4);
        assert_eq!(page_or_end(Some(1), 4).expect("before the first"), 0);
        assert!(page_or_end(Some(5), 4).is_err());
    }

    #[test]
    fn redaction_is_one_form_or_the_other() {
        assert!(redactions(Some(1), &["0,0,10,10".into()], None, 2).is_ok());
        assert!(redactions(None, &[], Some("all"), 2).is_ok());
        assert!(redactions(Some(1), &[], None, 2).is_err(), "a page and no region");
        assert!(redactions(Some(1), &["0,0,10,10".into()], Some("all"), 2).is_err());
    }
}
