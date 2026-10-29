use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Common options for PDF ingestion/reading
// Each bool is one `--flag` that clap parses for us. Grouping them into a
// sub-struct would only move the same flags one level down and break the
// flattened command line.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is a command-line flag; a sub-struct would only move them a level down and break the flattened command line"
)]
#[derive(clap::Args, Debug, Clone)]
pub struct IngestArgs {
    /// Disable active 2-pass refinement: metadata is not normalised, and content streams
    /// are sublimated when they are interpreted rather than when the file is opened.
    ///
    /// **The help said "UTF-8 normalization" alone until 2026-09-09**, and a caller who
    /// read that and reached for it got a page missing 288 Type 3 glyphs and every marked
    /// content section — the interpreter had a second, incomplete reader for unrefined
    /// streams. It has one reader now, so this flag costs what it says and no more.
    #[arg(long)]
    pub no_refinement: bool,
    // Visible again: ADR-0007 hid this because nothing read `sublime_metadata`, and
    // said un-hiding was the last step of implementing it rather than the first.
    // ADR-0013 implemented it.
    /// Keep /Info and the metadata stream as the file has them, rather than settling
    /// them into one state and reporting where they disagree (14.3.3)
    #[arg(long)]
    pub no_metadata_recovery: bool,
    // Visible again: ADR-0007 hid this because nothing read `color_policy`.
    // Color space validation (Clause 8.6) in active refinement now reads it.
    /// Use relaxed color validation policy
    #[arg(long)]
    pub relaxed_color: bool,
    /// Force fallback to system fonts if embedded font parsing fails
    #[arg(long)]
    pub force_fallback: bool,
    // `IngestionOptions::password` was hardcoded `None` here, so every command that
    // opens a document could only ever open one with an empty user password.
    /// Password to open an encrypted document with
    #[arg(long)]
    pub password: Option<String>,
    /// DER certificate a public-key encrypted document (7.6.5) was addressed to
    #[arg(
        long = "recipient-certificate",
        id = "recipient_certificate",
        requires = "recipient_key"
    )]
    pub recipient_certificate: Option<PathBuf>,
    /// DER PKCS#8 private key for that certificate
    #[arg(long = "recipient-key", id = "recipient_key", requires = "recipient_certificate")]
    pub recipient_key: Option<PathBuf>,
    /// PKCS#12 (.p12 / .pfx) bundle holding the recipient's certificate and private key,
    /// opened with --password
    #[arg(
        long = "recipient-pkcs12",
        visible_alias = "recipient-pfx",
        conflicts_with_all = ["recipient_certificate", "recipient_key"]
    )]
    pub recipient_pkcs12: Option<PathBuf>,
}

/// **Fallible, because a recipient's certificate and key are files.** A path that cannot
/// be read is the command's error, said and returned; it was a `panic!` here, which a
/// release build turns into an abort with a backtrace prompt (ROADMAP Z-3).
impl TryFrom<IngestArgs> for fepdf::IngestionOptions {
    type Error = anyhow::Error;

    fn try_from(args: IngestArgs) -> anyhow::Result<Self> {
        let read = |path: &std::path::Path| {
            std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))
        };
        let recipient = match (args.recipient_certificate, args.recipient_key) {
            (Some(certificate), Some(key)) => Some((read(&certificate)?, read(&key)?)),
            _ => None,
        };
        let pkcs12 = match args.recipient_pkcs12 {
            Some(path) => Some((read(&path)?, args.password.clone().unwrap_or_default())),
            None => None,
        };
        Ok(Self {
            active_refinement: !args.no_refinement,
            sublime_metadata: !args.no_metadata_recovery,
            color_policy: if args.relaxed_color {
                fepdf::ColorPolicy::Relaxed
            } else {
                fepdf::ColorPolicy::Strict
            },
            force_fallback: args.force_fallback,
            password: args.password,
            // Read here rather than in the engine: a path that does not exist is the
            // frontend's problem, and a certificate that does not parse is the
            // engine's. Keeping the two apart means the message names the right one.
            recipient,
            recipient_pkcs12: pkcs12,
            progress_callback: None,
        })
    }
}

/// Common options for PDF writing/optimization
// Each bool is one `--flag` that clap parses for us. Grouping them into a
// sub-struct would only move the same flags one level down and break the
// flattened command line.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is a command-line flag; a sub-struct would only move them a level down and break the flattened command line"
)]
#[derive(clap::Args, Debug, Clone)]
pub struct SaveArgs {
    // Was `--compress`, opting *in*. The GUI has always defaulted to compressing, so
    // the same operation behaved differently depending on which frontend asked for it —
    // and `publish upgrade` wrote 27 MB from a 15 MB source. The default lives in
    // `SaveOptions` now and this inverts it.
    /// Write streams uncompressed (FlateDecode is applied by default)
    #[arg(long)]
    pub no_compress: bool,
    /// Strip descriptive metadata
    #[arg(long)]
    pub strip: bool,
    // Hidden, and renamed so it stops colliding with the one that works.
    //
    // The `id` matters as much as the flag. Both this and `IngestArgs::password`
    // defaulted their clap id to the field name, so every command flattening both —
    // `publish upgrade` and `publish sign` — panicked at startup. Only in debug builds,
    // because clap's duplicate check is a `debug_assert`, which is why release-only
    // verification never saw it.
    /// Encrypt the output with a password (AES-256)
    #[arg(long = "encrypt-password", id = "encrypt_password")]
    pub password: Option<String>,
    /// Password carrying owner rights, if it differs from the one that opens the file
    #[arg(long = "owner-password", id = "owner_password", requires = "encrypt_password")]
    pub owner_password: Option<String>,
    /// Encrypt the output to this DER certificate (7.6.5). Repeat for more recipients.
    /// Only the certificate is needed — encrypting to someone uses their public half
    #[arg(long = "encrypt-to", id = "encrypt_to", conflicts_with = "encrypt_password")]
    pub encrypt_to: Vec<PathBuf>,
    /// Write loose objects and a classic cross-reference table, instead of packing
    /// objects into object streams (7.5.7). Larger, and readable in a text editor
    #[arg(long = "no-obj-stm")]
    pub no_obj_stm: bool,
    /// Set the document's natural language, a BCP 47 tag (e.g. "en-US", "ja")
    #[arg(long)]
    pub lang: Option<String>,
    /// Override document title
    #[arg(long)]
    pub title: Option<String>,
    /// Override document author
    #[arg(long)]
    pub author: Option<String>,
    /// Set the copyright notice, written as `dc:rights` in the XMP packet
    #[arg(long)]
    pub copyright: Option<String>,
    // No longer hidden, and it was hidden for a reason that has gone: permissions live
    // in `/Encrypt` (7.6.4.2), and this engine wrote no `/Encrypt`. It writes one now,
    // so `/P` has somewhere to go. Without `--encrypt-password` there is still nowhere,
    // which is what `requires` says.
    // No clap constraint: `requires` takes one argument and `/P` needs *either*
    // encryption flag. `required_unless_present_any` says the opposite of what it reads
    // like — it made `--permissions` mandatory on every save — so the check is below,
    // where the message can say why.
    /// Grant only these permissions: print, modify, copy, annotate, forms, assemble,
    /// print-high. Everything unnamed is denied. Extracting for accessibility is always
    /// granted, as PDF 2.0 requires; `accessibility` is accepted and changes nothing. Needs
    /// one of --encrypt-password or --encrypt-to, since /P lives in /Encrypt
    #[arg(long)]
    pub permissions: Option<String>,
    /// Text string encoding for non-ASCII characters (utf16be, utf8)
    #[arg(long, default_value = "utf16be")]
    pub string_encoding: String,
    /// Perform simulation without writing output file
    #[arg(long)]
    pub dry_run: bool,
}

impl SaveArgs {
    /// Rejects a combination clap cannot express.
    ///
    /// `/P` lives in `/Encrypt` (7.6.4.2), so asking for permissions without asking for
    /// encryption is asking for a value with nowhere to go — which is the state
    /// `--permissions` was hidden in for as long as nothing wrote an `/Encrypt` at all.
    pub fn check(&self) -> Result<()> {
        if self.permissions.is_some() && self.password.is_none() && self.encrypt_to.is_empty() {
            anyhow::bail!(
                "--permissions needs --encrypt-password or --encrypt-to: /P lives in \
                 /Encrypt, and an unencrypted file has none"
            );
        }
        Ok(())
    }
}

impl TryFrom<SaveArgs> for fepdf::SaveOptions {
    type Error = anyhow::Error;

    /// The options a save is written with.
    ///
    /// **Fallible, because a certificate is a file**: one `--encrypt-to` names that cannot
    /// be read is said, naming the file, rather than panicking (Rule 2, ROADMAP Y-F3). It
    /// was a `From` that called `panic!`.
    fn try_from(args: SaveArgs) -> Result<Self> {
        let recipients = args
            .encrypt_to
            .iter()
            .map(|p| {
                std::fs::read(p).map_err(|e| {
                    anyhow::anyhow!("cannot read the certificate {}: {e}", p.display())
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            compress: !args.no_compress,
            compression_level: 9,
            strip: args.strip,
            password: args.password,
            owner_password: args.owner_password,
            recipients,
            obj_stm: !args.no_obj_stm,
            lang: args.lang,
            title: args.title,
            author: args.author,
            copyright: args.copyright,
            permissions: args.permissions,
            string_encoding: match args.string_encoding.to_lowercase().as_str() {
                "utf8" => fepdf::StringEncoding::Utf8,
                _ => fepdf::StringEncoding::Utf16BE,
            },
            creation_date: None,
            dry_run: args.dry_run,
            stamped_at: source_date_epoch(),
        })
    }
}

/// `SOURCE_DATE_EPOCH`, the reproducible-builds convention for "the time this output
/// should claim": seconds since the Unix epoch. Unset or unparsable is the clock.
fn source_date_epoch() -> Option<u64> {
    std::env::var("SOURCE_DATE_EPOCH").ok()?.trim().parse().ok()
}

#[derive(Parser, Debug)]
#[command(name = "fepdf")]
#[command(author = "fepdf Developers")]
#[command(version)]
#[command(about = "fepdf: The Universal PDF Toolkit for Compliance, Optimization, and Manipulation", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Inspect document characteristics (Read-Only)
    Inspect {
        #[command(subcommand)]
        sub: InspectSubcommands,
    },
    /// Edit document pages and structure (Interactive & Structural Edit)
    Edit {
        #[command(subcommand)]
        sub: EditSubcommands,
    },
    /// Publish final compliance-certified outputs
    Publish {
        #[command(subcommand)]
        sub: PublishSubcommands,
    },
    /// Low-level debugging and inspection tools
    Debug {
        #[command(subcommand)]
        sub: DebugSubcommands,
    },
    /// Display open source credits and licenses
    Credits,
}

#[derive(Subcommand, Debug)]
pub enum InspectSubcommands {
    /// Display document information and font summary
    Info {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Perform detailed compliance audit (UA-2, ISO 32000-2)
    Audit {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Extract text content
    Text {
        /// Input PDF file
        input: PathBuf,
        /// Pages to extract text from (comma-separated or range, e.g., 1-5)
        #[arg(short, long)]
        pages: Option<String>,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Report every catalogue entry (7.7.2), and what the engine can make of it
    Catalog {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// List every Table 29 key, including those this file does not carry
        #[arg(long)]
        all: bool,
    },
    /// Report what protects the document (7.6), and how far the engine conforms
    Encryption {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// Password to open the document with
        #[arg(long, default_value = "")]
        password: String,
        /// DER certificate a public-key encrypted document (7.6.5) was addressed to
        #[arg(long, id = "certificate", requires = "key")]
        certificate: Option<PathBuf>,
        /// DER PKCS#8 private key for that certificate
        #[arg(long, id = "key", requires = "certificate")]
        private_key: Option<PathBuf>,
        /// PKCS#12 (.p12 / .pfx) bundle holding the recipient's certificate and private key,
        /// opened with --password
        #[arg(long, visible_alias = "pfx", conflicts_with_all = ["certificate", "key"])]
        pkcs12: Option<PathBuf>,
    },
    /// Report interactive features: annotations, form fields, actions, outline
    Interactive {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
    },
    /// Report file layout: revisions, cross-reference form, object storage, decisions
    Structure {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
    },
    /// Dump hierarchical logical structure tree
    Tree {
        /// Input PDF file
        input: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Report what the document does when opened, and what it takes to fire each action
    Actions {
        /// Input PDF file
        input: PathBuf,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// Print each script and target in full rather than to one line
        #[arg(long)]
        full: bool,
    },
    /// Report how much of what these files present the engine reads the contents of
    Coverage {
        /// Input PDF files. More than one is the point: the figure is over a corpus.
        inputs: Vec<PathBuf>,
        /// Output format (text, json, markdown)
        #[arg(short, long, default_value = "text")]
        format: String,
        /// List every construct that has no reader, per axis
        #[arg(long)]
        unread: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum EditSubcommands {
    #[command(flatten)]
    Pages(PageEdit),
    /// Apply any operation, written as the JSON fepdf-mcp's apply_operation takes
    ///
    /// Each value is one operation or an array of them, applied in order: `--op '"Retag"'`,
    /// `--op '{"RemovePages": {"Pages": [0]}}'`. One that fails stops the rest.
    Apply {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// An operation, or an array of them, as JSON; repeat for more
        #[arg(long = "op", value_name = "JSON")]
        ops: Vec<String>,
        /// A file holding an operation, or an array of them, as JSON; applied after --op
        #[arg(long, value_name = "FILE")]
        ops_file: Option<PathBuf>,
        /// Leave the form's own ECMAScript calculation order (/CO) unrun after a field
        /// changes; fields computed from it are left stale, and the output records it
        #[arg(long)]
        no_scripts: bool,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Merge multiple PDF files into one
    Merge {
        /// Input PDF files
        inputs: Vec<PathBuf>,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Split or extract pages from a PDF
    Split {
        /// Input PDF file
        input: PathBuf,
        /// Output directory or file pattern
        #[arg(short, long)]
        output: PathBuf,
        /// Page range (e.g., 1-5, 10)
        #[arg(long)]
        pages: Option<String>,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Rotate specific pages in the document
    Rotate {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Pages to rotate (comma-separated, e.g., 1,3-5) (default: all)
        #[arg(short, long)]
        pages: Option<String>,
        /// Rotation angle (90, 180, 270)
        #[arg(short, long)]
        angle: i32,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Attempt to repair a corrupted PDF document
    Repair {
        /// Input corrupted PDF file
        input: PathBuf,
        /// Output repaired PDF file
        output: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Heuristically re-tag the document logical structure for UA-2
    Tag {
        /// Input PDF file
        input: PathBuf,
        /// Output repaired PDF file (Explicitly required)
        #[arg(short, long)]
        output: PathBuf,
        /// Enable interactive Wizard Mode
        #[arg(short, long)]
        wizard: bool,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Create a PDF Portfolio / Collection
    Portfolio {
        /// Output PDF portfolio file
        #[arg(short, long)]
        output: PathBuf,
        /// Input files to embed into portfolio
        #[arg(short, long)]
        files: Vec<PathBuf>,
        /// Optional cover page PDF
        #[arg(long)]
        cover: Option<PathBuf>,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Apply Bates numbering to PDF pages
    Bates {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Bates prefix (e.g. "CONFIDENTIAL-")
        #[arg(long, default_value = "")]
        prefix: String,
        /// Starting number
        #[arg(long, default_value_t = 1)]
        start_number: u64,
        /// Total digits count for padding (e.g. 6)
        #[arg(long, default_value_t = 6)]
        digits: usize,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Attach an Associated File (/AF) to PDF
    Attach {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// File to attach
        #[arg(long)]
        file: PathBuf,
        /// Semantic relationship (Source, Data, Supplement, Alternative)
        #[arg(long, default_value = "Data")]
        relationship: String,
        /// MIME type (e.g. "text/xml")
        #[arg(long, default_value = "application/octet-stream")]
        mime_type: String,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Make a PDF of pictures — JPEG, PNG or TIFF, one page to each picture and every page
    /// of a TIFF — or put them into a document with --into (ADR-0123)
    Images {
        /// The pictures, in page order
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// A document to put the pages into, rather than a new one
        #[arg(long)]
        into: Option<PathBuf>,
        /// Where in that document, counting pages from 1; the end where absent
        #[arg(long)]
        at: Option<usize>,
        /// A sheet every page is, the picture fitted inside it: A3, A4, A5, B4, B5,
        /// Letter, Legal or Tabloid. Each page is its picture's size where absent
        #[arg(long)]
        sheet: Option<String>,
        /// Ingestion control options, for --into
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Make a PDF of a plain text file — UTF-8, or UTF-16 with a byte order mark — or
    /// put its pages into a document with --into: lines broken by UAX #14, pages broken
    /// where they fill, and each paragraph a blank line ends tagged /P (ADR-0124)
    Text {
        /// The text file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// A document to put the pages into, rather than a new one
        #[arg(long)]
        into: Option<PathBuf>,
        /// Where in that document, counting pages from 1; the end where absent
        #[arg(long)]
        at: Option<usize>,
        /// The sheet: A3, A4, A5, B4, B5, Letter, Legal or Tabloid. A4 where absent
        #[arg(long)]
        sheet: Option<String>,
        /// The size the text is set at, in points
        #[arg(long, default_value_t = 10.5)]
        size: f32,
        /// The margin at each edge, in points. The text's language is --lang, which says
        /// it of the document and of each paragraph
        #[arg(long, default_value_t = 72.0)]
        margin: f32,
        /// Ingestion control options, for --into
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Write the document's comments to an FDF file (ISO 32000-2 12.7.8), or to XFDF
    /// (ISO 19444-1) when the output ends in .xfdf
    FdfExport {
        /// Input PDF file
        input: PathBuf,
        /// Output FDF or XFDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Write the form's field values (Table 249, ISO 19444-1 6.3) rather than the
        /// comments. fdf-import takes either, by what the file carries
        #[arg(long)]
        form: bool,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Put the comments and form values of an FDF or XFDF file onto the document: a
    /// comment of the same /NM on its page is replaced and any other added (ADR-0117); a
    /// value fills the field of its name, and no field is made (ADR-0125)
    FdfImport {
        /// Input PDF file
        input: PathBuf,
        /// The FDF or XFDF file whose comments are imported
        #[arg(long)]
        fdf: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Set page numbering labels (/PageLabels)
    PageLabel {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Label style (decimal, lower-roman, upper-roman, lower-alpha, upper-alpha)
        #[arg(long, default_value = "decimal")]
        style: String,
        /// Optional label prefix
        #[arg(long)]
        prefix: Option<String>,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Set GIS geographic anchor (/Geo)
    Geo {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// Latitude in degrees
        #[arg(long)]
        lat: f64,
        /// Longitude in degrees
        #[arg(long)]
        lon: f64,
        /// Coordinate Reference System WKT
        #[arg(long, default_value = "GEOGCS[\"WGS 84\"]")]
        crs: String,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Lay text an OCR engine read over a page, invisibly (ROADMAP W-O1)
    TextLayer {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        #[arg(short, long)]
        output: PathBuf,
        /// The page, counting from 1
        #[arg(long)]
        page: usize,
        /// A JSON file: {"items": [{"text": .., "rect": [l, b, r, t]}]} in page points,
        /// or with "pixel_to_page": [a, b, c, d, e, f] and each rect [l, t, r, b] in
        /// the pixels of the picture that transform belongs to
        #[arg(long)]
        json: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
}

/// The input and output every page subcommand takes, with how to read and write them.
#[derive(clap::Args, Debug)]
pub struct EditIo {
    /// Input PDF file
    pub input: PathBuf,
    /// Output PDF file
    #[arg(short, long)]
    pub output: PathBuf,
    /// Ingestion control options
    #[command(flatten)]
    pub ingest: IngestArgs,
    /// Output optimization options
    #[command(flatten)]
    pub save: SaveArgs,
}

/// Page work by name (ROADMAP AD-1b). Each builds operations and nothing else; pages are
/// counted from 1, and `--pages` takes `1-3,5` or `all`, every page when it is left out.
#[derive(Subcommand, Debug)]
pub enum PageEdit {
    /// Remove pages
    Remove {
        #[command(flatten)]
        io: EditIo,
        /// The pages to remove
        #[arg(long)]
        pages: Option<String>,
    },
    /// Move pages, together, to before another page
    Move {
        #[command(flatten)]
        io: EditIo,
        /// The pages to move
        #[arg(long)]
        pages: String,
        /// The page they go before, in the current numbering; after the last if left out
        #[arg(long)]
        before: Option<usize>,
    },
    /// Duplicate pages, each copy after its original
    Duplicate {
        #[command(flatten)]
        io: EditIo,
        /// The pages to duplicate
        #[arg(long)]
        pages: Option<String>,
    },
    /// Insert every page of another PDF
    Insert {
        #[command(flatten)]
        io: EditIo,
        /// The PDF whose pages are inserted
        #[arg(long)]
        from: PathBuf,
        /// The page they go before; after the last if left out
        #[arg(long)]
        before: Option<usize>,
    },
    /// Crop pages to a rectangle
    Crop {
        #[command(flatten)]
        io: EditIo,
        /// The pages to crop
        #[arg(long)]
        pages: Option<String>,
        /// What to keep: left,bottom,right,top in page points
        #[arg(long)]
        keep: String,
        /// Take what falls outside out of the file, not only out of view
        #[arg(long)]
        remove_outside: bool,
    },
    /// Put pages on another sheet size, or scale what they draw
    Resize {
        #[command(flatten)]
        io: EditIo,
        /// The pages to resize
        #[arg(long)]
        pages: Option<String>,
        /// The sheet: A3, A4, A5, Letter and the others `--sheet ?` lists
        #[arg(long)]
        sheet: Option<String>,
        /// keep, fit, fill, or a factor such as 0.9
        #[arg(long, default_value = "fit")]
        scale: String,
    },
    /// Cut one page into several, by a grid
    SplitPage {
        #[command(flatten)]
        io: EditIo,
        /// The page to cut
        #[arg(long)]
        page: usize,
        /// Columns x rows, such as 2x1
        #[arg(long)]
        grid: String,
    },
    /// Put several pages on each sheet, by a grid
    Combine {
        #[command(flatten)]
        io: EditIo,
        /// The pages to combine
        #[arg(long)]
        pages: Option<String>,
        /// Columns x rows on each sheet, such as 2x1
        #[arg(long)]
        grid: String,
        /// The sheet; the pages' own size laid side by side if left out
        #[arg(long)]
        sheet: Option<String>,
    },
    /// Remove what lies under rectangles, or apply the redaction marks a file carries
    Redact {
        #[command(flatten)]
        io: EditIo,
        /// The page the regions are on
        #[arg(long)]
        page: Option<usize>,
        /// left,bottom,right,top in page points; repeat for more
        #[arg(long = "region")]
        regions: Vec<String>,
        /// Apply the /Redact annotations on these pages instead (or `all`)
        #[arg(long)]
        marked: Option<String>,
    },
    /// Write a line of text on pages: a header, a footer or a watermark
    Decorate {
        #[command(flatten)]
        io: EditIo,
        /// The pages to decorate
        #[arg(long)]
        pages: Option<String>,
        /// The text
        #[arg(long)]
        text: String,
        /// top-left, top-center, top-right, bottom-left, bottom-center or bottom-right
        #[arg(long, default_value = "bottom-center")]
        position: String,
    },
    /// Fill form fields by name
    Fill {
        #[command(flatten)]
        io: EditIo,
        /// A text field: NAME=VALUE; repeat for more
        #[arg(long)]
        text: Vec<String>,
        /// A choice field: NAME=VALUE
        #[arg(long)]
        choose: Vec<String>,
        /// A check box to tick, by name
        #[arg(long)]
        check: Vec<String>,
        /// A check box to clear, by name
        #[arg(long)]
        uncheck: Vec<String>,
        /// Leave the form's own ECMAScript calculation order (/CO) unrun after a field
        /// changes; fields computed from it are left stale, and the output records it
        #[arg(long)]
        no_scripts: bool,
    },
    /// Draw each annotation's appearance into the page's content and remove the annotations
    Flatten {
        #[command(flatten)]
        io: EditIo,
        /// The pages to flatten
        #[arg(long)]
        pages: Option<String>,
    },
}

/// What `publish sign` signs, and with what.
///
/// **One declaration rather than three.** The subcommand variant, `main.rs`'s
/// destructuring of it and `handle_sign`'s parameter list each carried the same eight
/// names, forwarded by position through two runs of same-typed values — four `PathBuf`
/// and three `Option<String>` — where transposing a pair type-checks and signs with the
/// key where the certificate belongs. Nothing compared the three lists.
#[derive(clap::Args, Debug)]
pub struct SignArgs {
    /// Input PDF file
    pub input: PathBuf,
    /// Output signed PDF file
    pub output: PathBuf,
    /// DER-encoded X.509 certificate
    #[arg(long, id = "certificate", requires = "private_key", required_unless_present = "pkcs12")]
    pub certificate: Option<PathBuf>,
    /// DER-encoded PKCS#8 private key
    #[arg(long, id = "private_key", requires = "certificate", required_unless_present = "pkcs12")]
    pub private_key: Option<PathBuf>,
    /// PKCS#12 (.p12 / .pfx) bundle holding the signing certificate and private key
    #[arg(long, visible_alias = "pfx", conflicts_with_all = ["certificate", "private_key"])]
    pub pkcs12: Option<PathBuf>,
    /// Password for the PKCS#12 bundle (defaults to --password if not given separately)
    #[arg(long = "pkcs12-password", id = "pkcs12_password", requires = "pkcs12")]
    pub pkcs12_password: Option<String>,
    /// Reason for signing
    #[arg(long)]
    pub reason: Option<String>,
    /// Location of signing
    #[arg(long)]
    pub location: Option<String>,
    /// Signer name, used only if the certificate states none
    #[arg(long)]
    pub name: Option<String>,
    /// Page number carrying the signature field (default 1)
    #[arg(long, default_value_t = 1)]
    pub page: usize,
}

#[derive(Subcommand, Debug)]
pub enum PublishSubcommands {
    /// Upgrade document to PDF 2.0, identified as PDF/A-4 or PDF/UA-2 (X-6 is refused)
    Upgrade {
        /// Input PDF file
        input: PathBuf,
        /// Output PDF file
        output: PathBuf,
        /// Target standard (a4, ua2; x6 is refused, its identification not being known)
        #[arg(long)]
        standard: Option<String>,
        /// Optional ICC color profile path
        #[arg(long)]
        icc_profile: Option<PathBuf>,
        /// Opt-in for Fast Web View (Linearization)
        #[arg(long)]
        linearize: bool,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Render a PDF page to an image (PNG, JPEG)
    Render {
        /// Input PDF file
        input: PathBuf,
        /// Output image file (format detected from extension)
        output: PathBuf,
        /// Page number to render (default 1)
        #[arg(short, long, default_value_t = 1)]
        page: usize,
        /// Rasterise on the CPU rather than the GPU, for an image that repeats
        ///
        /// The engine encodes the same scene for a page every time; vello's GPU pipeline
        /// then turns that one scene into more than one image, an isolated pixel apart.
        /// The CPU shaders give one. A check that compares images byte for byte needs
        /// this; a caller who wants a picture does not.
        #[arg(long)]
        cpu: bool,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Sign this engine's output with a certificate and key (DER pair or PKCS#12)
    ///
    /// What is signed is the file this command writes, not the input: the engine
    /// normalises a document at load, so the input's bytes no longer exist by the time
    /// there is anything to sign (ADR-0014). Pass `--pkcs12` (or `--pfx`) with
    /// `--password` / `--pkcs12-password`, or both `--certificate` and `--private-key` as
    /// DER (`openssl x509 -outform der` and `openssl pkcs8 -topk8 -nocrypt -outform der`).
    Sign {
        /// What to sign, with what
        #[command(flatten)]
        sign: SignArgs,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
        /// Output optimization options
        #[command(flatten)]
        save: SaveArgs,
    },
    /// Check every signature a file carries
    ///
    /// Reports whether each signature verifies over the bytes its `/ByteRange` names,
    /// and whether that range is the whole file. It does not decide whether the
    /// certificate should be trusted — see the note it prints.
    VerifySignature {
        /// Input PDF file
        input: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
}

#[derive(Subcommand, Debug)]
pub enum DebugSubcommands {
    /// Dump a specific PDF object
    Dump {
        /// Input PDF file
        input: PathBuf,
        /// Object ID to dump
        #[arg(long)]
        obj: u32,
        /// Gen number (default 0)
        #[arg(long, default_value_t = 0)]
        gen_num: u16,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Display arena memory and object statistics
    Stats {
        /// Input PDF file
        input: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Extract raw font data
    FontExtract {
        /// Input PDF file
        input: PathBuf,
        /// Object ID of the font
        obj_num: u32,
        /// Output file path
        output: PathBuf,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
    /// Trace glyph mapping for a specific character
    TraceGlyph {
        /// Input PDF file
        input: PathBuf,
        /// Unicode character or hex code (e.g., "A" or "U+0041")
        #[arg(short, long)]
        unicode: String,
        /// Specific font name to trace (optional, scans all if omitted)
        #[arg(short, long)]
        font: Option<String>,
        /// Ingestion control options
        #[command(flatten)]
        ingest: IngestArgs,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **clap's own check, over the whole command tree, which nothing ran.**
    ///
    /// `SaveArgs::password` and `IngestArgs::password` both defaulted their clap id to
    /// the field name, so every command flattening both — `publish upgrade` and
    /// `publish sign` — panicked the moment it started. Only in debug builds, because
    /// clap's duplicate check is a `debug_assert` and verification ran release. Those two
    /// ids are explicit now; this runs the check over every command rather than over the
    /// two that were caught, and it runs in `cargo test`, which is a debug build.
    /// **A certificate that cannot be read is said, naming it, not a panic** (Rule 2,
    /// ROADMAP Y-F3). Turning the arguments into save options read each `--encrypt-to`
    /// file with `panic!` on failure.
    #[test]
    fn an_unreadable_certificate_is_an_error_naming_it() {
        #[derive(Parser)]
        struct Saving {
            #[command(flatten)]
            save: SaveArgs,
        }
        let parsed = Saving::try_parse_from(["fepdf", "--encrypt-to", "/no/such/cert.der"])
            .expect("the save arguments parse");
        let refused = fepdf::SaveOptions::try_from(parsed.save).expect_err("it was read");
        assert!(refused.to_string().contains("/no/such/cert.der"), "{refused}");
    }

    #[test]
    fn every_command_survives_claps_own_checks() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    /// **`sign` carries ten arguments and they are forwarded by position.**
    ///
    /// Four of them are `PathBuf` and three are `Option<String>`, so transposing a pair
    /// inside either group type-checks: signing with the private key where the
    /// certificate belongs is a compiling program. The list is written out three times —
    /// here, destructured in `main.rs`, and again as `handle_sign`'s parameters — and
    /// nothing compares the three. This pins which flag reaches which field.
    #[test]
    fn every_signing_flag_lands_in_its_own_field() {
        let cli = Cli::try_parse_from([
            "fepdf",
            "publish",
            "sign",
            "in.pdf",
            "out.pdf",
            "--certificate",
            "cert.der",
            "--private-key",
            "key.der",
            "--reason",
            "a reason",
            "--location",
            "a location",
            "--name",
            "a name",
            "--page",
            "3",
        ])
        .expect("the signing command line parses");

        let Commands::Publish { sub: PublishSubcommands::Sign { sign, .. } } = cli.command else {
            panic!("`publish sign` parsed as something else");
        };
        let SignArgs {
            input,
            output,
            certificate,
            private_key,
            pkcs12,
            pkcs12_password,
            reason,
            location,
            name,
            page,
        } = sign;

        assert_eq!(input, PathBuf::from("in.pdf"));
        assert_eq!(output, PathBuf::from("out.pdf"));
        assert_eq!(certificate.as_deref(), Some(std::path::Path::new("cert.der")), "--certificate");
        assert_eq!(private_key.as_deref(), Some(std::path::Path::new("key.der")), "--private-key");
        assert!(pkcs12.is_none() && pkcs12_password.is_none());
        assert_eq!(reason.as_deref(), Some("a reason"), "--reason");
        assert_eq!(location.as_deref(), Some("a location"), "--location");
        assert_eq!(name.as_deref(), Some("a name"), "--name");
        assert_eq!(page, 3, "--page");
    }

    /// `--page` defaults to the first page, and the optional strings to nothing.
    #[test]
    fn signing_without_the_optional_flags_takes_the_documented_defaults() {
        let cli = Cli::try_parse_from([
            "fepdf",
            "publish",
            "sign",
            "in.pdf",
            "out.pdf",
            "--certificate",
            "cert.der",
            "--private-key",
            "key.der",
        ])
        .expect("the shortest signing command line parses");

        let Commands::Publish { sub: PublishSubcommands::Sign { sign, .. } } = cli.command else {
            panic!("`publish sign` parsed as something else");
        };
        let SignArgs { page, reason, location, name, .. } = sign;
        assert_eq!(page, 1, "the default page");
        assert!(reason.is_none() && location.is_none() && name.is_none());
    }

    /// Covers the mapping from flags to options and nothing beyond it.
    ///
    /// `color_policy` is asserted here and read by nobody (ADR-0007). This test passed
    /// throughout, because setting a field correctly is all it ever claimed. Whether an
    /// option *does* anything is a question about ingestion, not about `From`, and it
    /// is answered by varying one flag and comparing the documents that come out —
    /// which for `sublime_metadata`, now that ADR-0013 has made it live, the tests in
    /// `fepdf_model::metadata` do.
    /// A recipient certificate and key that cannot be read are the command's error, naming
    /// the path, as Y-F3 made `--encrypt-to` say it. Opening a document read them with
    /// `panic!`, an abort in a release build, and the grep holding Rule 2 did not see it
    /// (ROADMAP Z-3).
    #[test]
    fn an_unreadable_recipient_key_is_an_error_naming_it() {
        let missing = std::path::PathBuf::from("/nonexistent/fepdf/recipient.der");
        let args = IngestArgs {
            no_refinement: false,
            no_metadata_recovery: false,
            relaxed_color: false,
            force_fallback: false,
            password: None,
            recipient_certificate: Some(missing.clone()),
            recipient_key: Some(missing),
            recipient_pkcs12: None,
        };
        let refused = fepdf::IngestionOptions::try_from(args).expect_err("it cannot read it");
        assert!(refused.to_string().contains("/nonexistent/fepdf/recipient.der"), "{refused}");
    }

    #[test]
    fn test_ingest_args_conversion() {
        let args = IngestArgs {
            no_refinement: true,
            no_metadata_recovery: false,
            relaxed_color: true,
            force_fallback: false,
            password: None,
            recipient_certificate: None,
            recipient_key: None,
            recipient_pkcs12: None,
        };
        let opts: fepdf::IngestionOptions = args.try_into().expect("there are no files to read");
        assert!(!opts.active_refinement);
        assert!(opts.sublime_metadata);
        assert_eq!(opts.color_policy, fepdf::ColorPolicy::Relaxed);
    }
}
