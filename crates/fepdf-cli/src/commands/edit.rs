use anyhow::{Context, Result};
use fepdf::PdfDocument;
use inquire::Confirm;
use std::path::PathBuf;

use crate::args::{IngestArgs, SaveArgs};
use crate::formatters::save_reporting_permissions;
use crate::util::parse_page_range;

pub fn handle_merge(
    inputs: Vec<PathBuf>,
    output: PathBuf,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf merge: Combining {} files into {}", inputs.len(), output.display());
    let mut sources = Vec::new();
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    for path in inputs {
        let data =
            std::fs::read(&path).with_context(|| format!("Failed to read {}", path.display()))?;
        let doc = PdfDocument::open_with_options(data.into(), &ingest_options)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        sources.push(doc);
    }

    let merged = PdfDocument::merge(sources).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&merged, &output, &save_options)?;
    println!("SUCCESS: Merged output saved to {}", output.display());
    Ok(())
}

pub fn handle_split(
    input: PathBuf,
    output: PathBuf,
    pages: Option<String>,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf split: Extracting pages from {}", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let page_count = doc.page_count().map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let range_str = pages.unwrap_or_else(|| "all".to_string());
    let target_indices = parse_page_range(&range_str, page_count)?;

    let extracted = doc.extract_pages(target_indices).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&extracted, &output, &save_options)?;
    println!("SUCCESS: Extracted output saved to {}", output.display());
    Ok(())
}

pub fn handle_rotate(
    input: PathBuf,
    output: PathBuf,
    pages: Option<String>,
    angle: i32,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf rotate: Rotating pages in {} by {angle} degrees...", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let page_count = doc.page_count().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let range_str = pages.unwrap_or_else(|| "all".to_string());
    let target_pages = parse_page_range(&range_str, page_count)?;

    let quarter = fepdf::Quarter::from_degrees(angle)
        .ok_or_else(|| anyhow::anyhow!("Angle must be a multiple of 90 degrees"))?;

    doc.apply(fepdf::Operation::Rotate {
        pages: fepdf::PageSelection::Indices(target_pages),
        mode: fepdf::RotateMode::Absolute(quarter),
    })
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: Rotated output saved to {}", output.display());
    Ok(())
}

pub fn handle_repair(
    input: PathBuf,
    output: PathBuf,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf repair: Attempting to salvage corrupted document {}", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let doc = PdfDocument::open_and_repair_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: Repaired output saved to {}", output.display());
    Ok(())
}

pub fn handle_retag(
    input: PathBuf,
    output: PathBuf,
    wizard: bool,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!(
        "fepdf retag: {} -> {}",
        if wizard { "Wizard Mode" } else { "Automatic" },
        output.display()
    );
    let data = std::fs::read(&input).with_context(|| "Failed to read input")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    if wizard {
        println!("Wizard Mode: Reviewing heuristic structural candidates...");
        let candidates = doc.get_remediation_candidates().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        // Each yes is a position in the list, and all of them go to the engine as one
        // operation: the structure tree is rebuilt from the set, so applying them one at
        // a time would keep only the last.
        let mut confirmed = Vec::new();
        for (i, candidate) in candidates.iter().enumerate() {
            let prompt = format!("Page {}: {}?", candidate.page_index + 1, candidate.description);
            if Confirm::new(&prompt).with_default(true).prompt()? {
                confirmed.push(i);
            }
        }
        if candidates.is_empty() {
            println!("No remediation candidates found; the document is saved unchanged.");
        } else if confirmed.is_empty() {
            println!("No candidate confirmed; the document is saved unchanged.");
        } else {
            println!("Applying {} of {} candidates...", confirmed.len(), candidates.len());
            doc.apply(fepdf::Operation::RetagSelected { candidates: confirmed })
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        }
    } else {
        println!("Running automatic heuristic re-tagging rules...");
        doc.apply(fepdf::Operation::Retag).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: Re-tagged document saved to {}", output.display());
    Ok(())
}

pub fn handle_portfolio(
    output: PathBuf,
    files: Vec<PathBuf>,
    _cover: Option<PathBuf>,
    _ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!(
        "fepdf portfolio: Creating portfolio with {} files at {}",
        files.len(),
        output.display()
    );
    let mut items = Vec::new();
    for file_path in files {
        let file_name = file_path
            .file_name()
            .map_or_else(|| "file".to_string(), |n| n.to_string_lossy().to_string());
        let data = std::fs::read(&file_path)
            .with_context(|| format!("Failed to read file {}", file_path.display()))?;
        items.push(fepdf::PortfolioItem {
            filename: file_name,
            mime_type: None,
            description: None,
            size_bytes: data.len() as u64,
            data,
        });
    }

    let portfolio = fepdf::PortfolioCollection {
        view_mode: fepdf::CollectionViewMode::Details,
        initial_document: None,
        items,
    };

    let mut doc = PdfDocument::create_empty().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    doc.apply(fepdf::Operation::CreatePortfolio(portfolio))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: Portfolio saved to {}", output.display());
    Ok(())
}

pub fn handle_bates(
    input: PathBuf,
    output: PathBuf,
    prefix: String,
    start_number: u64,
    digits: usize,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf bates: Applying Bates numbering to {}", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let op = fepdf::Operation::ApplyBatesNumbering {
        pages: fepdf::PageSelection::All,
        prefix,
        start_number,
        digits,
        position: fepdf::DecorationPosition::BottomRight,
    };
    doc.apply(op).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: Output with Bates numbering saved to {}", output.display());
    Ok(())
}

pub fn handle_attach(
    input: PathBuf,
    output: PathBuf,
    file: PathBuf,
    relationship_str: String,
    mime_type: String,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf attach: Attaching {} to {}", file.display(), input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input PDF")?;
    let file_data = std::fs::read(&file).with_context(|| "Failed to read attachment file")?;
    let file_name = file
        .file_name()
        .map_or_else(|| "attached".to_string(), |n| n.to_string_lossy().to_string());

    let relationship = match relationship_str.to_lowercase().as_str() {
        "source" => fepdf::AFRelationship::Source,
        "supplement" => fepdf::AFRelationship::Supplement,
        "alternative" => fepdf::AFRelationship::Alternative,
        _ => fepdf::AFRelationship::Data,
    };

    let af =
        fepdf::AssociatedFile { filename: file_name, relationship, mime_type, data: file_data };

    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    doc.apply(fepdf::Operation::AttachAssociatedFile(af)).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: PDF with Associated File saved to {}", output.display());
    Ok(())
}

/// Writes the comments of `input` to `output` as FDF (12.7.8).
pub fn handle_fdf_export(
    input: &std::path::Path,
    output: &std::path::Path,
    form: bool,
    ingest: IngestArgs,
) -> Result<()> {
    let data = std::fs::read(input).with_context(|| "Failed to read input PDF")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let xml = output.extension().is_some_and(|e| e.eq_ignore_ascii_case("xfdf"));
    let written = match (xml, form) {
        (true, false) => doc.export_xfdf().map(String::into_bytes),
        (false, false) => doc.export_fdf(),
        (true, true) => doc.export_xfdf_form().map(String::into_bytes),
        (false, true) => doc.export_fdf_form(),
    }
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    std::fs::write(output, written).with_context(|| "Failed to write the file")?;
    let what = if form { "form values" } else { "comments" };
    println!("SUCCESS: {what} written to {}", output.display());
    Ok(())
}

/// Puts the comments of `fdf` onto `input`, and saves it as `output` (ADR-0117).
pub fn handle_fdf_import(
    input: &std::path::Path,
    fdf: &std::path::Path,
    output: &std::path::Path,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    let data = std::fs::read(input).with_context(|| "Failed to read input PDF")?;
    let fdf = std::fs::read(fdf).with_context(|| "Failed to read the FDF file")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    // XFDF is XML and FDF is PDF syntax: the first character that is not white space
    // says which (ISO 19444-1 5.5.2, ISO 32000-2 12.7.8.2.2).
    let xml = fdf.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<');
    let operation = if xml {
        fepdf::Operation::ImportXfdf { xfdf: fdf }
    } else {
        fepdf::Operation::ImportFdf { fdf }
    };
    doc.apply(operation).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, output, &save_options)?;
    println!("SUCCESS: comments and form values imported, saved to {}", output.display());
    Ok(())
}

/// Where `edit images` puts its pages: into a document, at a page, on a sheet.
pub struct Placing {
    /// The document, or a new one.
    pub into: Option<std::path::PathBuf>,
    /// The page they go before, counting from 1, or the end.
    pub at: Option<usize>,
    /// A sheet's name from `PageResize::SHEETS`.
    pub sheet: Option<String>,
}

/// A PDF of pictures, or pictures put into a document (ROADMAP AA-5).
pub fn handle_images(
    images: &[std::path::PathBuf],
    output: &std::path::Path,
    placing: Placing,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    let sheet = sheet_named(placing.sheet.as_deref())?;
    let mut pictures = Vec::with_capacity(images.len());
    for path in images {
        pictures.push(
            std::fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?,
        );
    }
    let doc = if let Some(into) = &placing.into {
        let data = std::fs::read(into).with_context(|| "Failed to read the document")?;
        let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
        let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let count = doc.page_count().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let at = placing.at.map_or(count, |page| page.saturating_sub(1));
        doc.apply(fepdf::Operation::InsertImages { images: pictures, at, sheet })
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        doc
    } else {
        PdfDocument::from_images(pictures, sheet).map_err(|e| anyhow::anyhow!("{e:?}"))?
    };
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, output, &save_options)?;
    println!("SUCCESS: {} picture(s) made into pages, saved to {}", images.len(), output.display());
    Ok(())
}

/// A PDF of a plain text file, or its pages put into a document (ROADMAP AA-6).
pub fn handle_text(
    input: &std::path::Path,
    output: &std::path::Path,
    placing: Placing,
    (size, margin): (f32, f32),
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    let bytes =
        std::fs::read(input).with_context(|| format!("Failed to read {}", input.display()))?;
    let text = PdfDocument::plain_text(&bytes).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let lang = save.lang.clone();
    let mut setting = fepdf::TextSetting { font_size: size, margin, lang, ..Default::default() };
    if let Some(sheet) = sheet_named(placing.sheet.as_deref())? {
        setting.sheet = sheet;
    }
    let doc = if let Some(into) = &placing.into {
        let data = std::fs::read(into).with_context(|| "Failed to read the document")?;
        let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
        let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let count = doc.page_count().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let at = placing.at.map_or(count, |page| page.saturating_sub(1));
        doc.apply(fepdf::Operation::InsertText { text, at, setting })
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        doc
    } else {
        PdfDocument::from_text(&text, setting).map_err(|e| anyhow::anyhow!("{e:?}"))?
    };
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, output, &save_options)?;
    println!("SUCCESS: {} set as pages, saved to {}", input.display(), output.display());
    Ok(())
}

/// The sheet `name` from `PageResize::SHEETS`, in points, or a refusal listing them.
fn sheet_named(name: Option<&str>) -> Result<Option<[f32; 2]>> {
    let Some(name) = name else { return Ok(None) };
    let known: Vec<&str> = fepdf::PageResize::SHEETS.iter().map(|(n, _)| *n).collect();
    let (w, h) = fepdf::PageResize::sheet(name).ok_or_else(|| {
        anyhow::anyhow!("no sheet is called {name:?}; the sheets are {}", known.join(", "))
    })?;
    #[expect(clippy::cast_possible_truncation, reason = "whole points, well inside f32")]
    let sheet = [w as f32, h as f32];
    Ok(Some(sheet))
}

pub fn handle_page_label(
    input: PathBuf,
    output: PathBuf,
    style_str: String,
    prefix: Option<String>,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf page-label: Setting page labels on {}", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input PDF")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let style = match style_str.to_lowercase().as_str() {
        "lower-roman" => fepdf::PageLabelStyle::LowerRoman,
        "upper-roman" => fepdf::PageLabelStyle::UpperRoman,
        "lower-alpha" => fepdf::PageLabelStyle::LowerAlpha,
        "upper-alpha" => fepdf::PageLabelStyle::UpperAlpha,
        _ => fepdf::PageLabelStyle::Decimal,
    };

    let labels = vec![fepdf::PageLabelSpec { start_page: 0, style, prefix, start_number: 1 }];

    doc.apply(fepdf::Operation::SetPageLabels(labels)).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: PDF with updated page labels saved to {}", output.display());
    Ok(())
}

pub fn handle_geo(
    input: PathBuf,
    output: PathBuf,
    lat: f64,
    lon: f64,
    crs: String,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    println!("fepdf geo: Setting GIS anchor ({lat}, {lon}) on {}", input.display());
    let data = std::fs::read(&input).with_context(|| "Failed to read input PDF")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let anchor = fepdf::GeoSpatialAnchor {
        page: 0,
        latitude: lat,
        longitude: lon,
        altitude_meters: None,
        crs_wkt: crs,
    };

    doc.apply(fepdf::Operation::SetGeospatialAnchor(anchor))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, &output, &save_options)?;
    println!("SUCCESS: PDF with GIS anchor saved to {}", output.display());
    Ok(())
}

/// What `edit text-layer --json` reads.
#[derive(serde::Deserialize)]
struct TextLayerFile {
    items: Vec<ReadText>,
    pixel_to_page: Option<[f64; 6]>,
}

/// One line an OCR engine read, and its box.
#[derive(serde::Deserialize)]
struct ReadText {
    text: String,
    rect: [f64; 4],
}

/// Lays the text in `json` over page `page` (counting from 1), invisibly.
pub fn handle_text_layer(
    input: &std::path::Path,
    output: &std::path::Path,
    page: usize,
    json: &std::path::Path,
    ingest: IngestArgs,
    save: SaveArgs,
) -> Result<()> {
    let Some(index) = page.checked_sub(1) else {
        anyhow::bail!("pages count from 1; there is no page 0");
    };
    let read: TextLayerFile = serde_json::from_slice(
        &std::fs::read(json).with_context(|| format!("Failed to read {}", json.display()))?,
    )
    .with_context(|| format!("{} is not a text layer", json.display()))?;
    let items = read
        .items
        .into_iter()
        .map(|r| fepdf::TextLayerItem {
            rect: read.pixel_to_page.map_or(r.rect, |to| fepdf::pixel_box_on_page(r.rect, to)),
            text: r.text,
        })
        .collect();
    let data = std::fs::read(input).with_context(|| "Failed to read input PDF")?;
    let ingest_options: fepdf::IngestionOptions = ingest.try_into()?;
    let mut doc = PdfDocument::open_with_options(data.into(), &ingest_options)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    doc.apply(fepdf::Operation::AddTextLayer { page: index, items })
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    save.check()?;
    let save_options: fepdf::SaveOptions = save.try_into()?;
    save_reporting_permissions(&doc, output, &save_options)?;
    println!("SUCCESS: PDF with a text layer on page {page} saved to {}", output.display());
    Ok(())
}
