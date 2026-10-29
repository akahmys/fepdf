//! Options that would silently weaken each other are refused when they are read
//! (ROADMAP AE-8c).
//!
//! `fepdf-cli` and `fepdf-gui` each refused these, in their own words, and the library
//! did not, so a caller built on the facade — `fepdf-mcp`, or anyone's — got the weaker
//! file without a word. Measured 2026-10-29: an owner password alone, and permissions
//! alone, each saved a file that opened with no password and restricted nothing.

use fepdf::{PdfDocument, SaveOptions, SignOptions};

fn document() -> PdfDocument {
    let bytes = fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_string(),
    ]);
    PdfDocument::open(bytes.into()).expect("the fixture opens")
}

fn output(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("fepdf-option-combination-{}-{name}.pdf", std::process::id()))
}

/// Saves with `options` and answers the refusal, after checking nothing was written.
fn refused(name: &str, options: &SaveOptions) -> String {
    let path = output(name);
    let _ = std::fs::remove_file(&path);
    let outcome = document().save_with_options(&path, "2.0", options);
    let written = path.exists();
    let _ = std::fs::remove_file(&path);
    let why = outcome.expect_err("the combination is refused").to_string();
    assert!(!written, "a refused save wrote {}", path.display());
    why
}

#[test]
fn an_owner_password_without_encryption_is_refused() {
    let options = SaveOptions { owner_password: Some("owner".into()), ..SaveOptions::default() };
    assert!(refused("owner", &options).contains("owner password"));
}

#[test]
fn permissions_without_encryption_are_refused() {
    let options = SaveOptions { permissions: Some("print".into()), ..SaveOptions::default() };
    assert!(refused("permissions", &options).contains("permissions"));
}

#[test]
fn an_owner_password_with_certificates_is_refused() {
    // 7.6.5 has no owner password, so it would be dropped. Refused before the
    // certificate is read, which is why one that is not a certificate does here.
    let options = SaveOptions {
        owner_password: Some("owner".into()),
        recipients: vec![b"not read".to_vec()],
        ..SaveOptions::default()
    };
    assert!(refused("owner_and_certificates", &options).contains("owner password"));
}

#[test]
fn a_password_with_permissions_still_saves() {
    let path = output("allowed");
    let options = SaveOptions {
        password: Some("open".into()),
        owner_password: Some("owner".into()),
        permissions: Some("print".into()),
        ..SaveOptions::default()
    };
    document().save_with_options(&path, "2.0", &options).expect("an ordinary protection saves");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn two_signing_identities_are_refused() {
    // The archive was used and the certificate and key ignored. Refused before either is
    // decoded, so neither has to be real.
    let path = output("two_identities");
    let sign = SignOptions {
        certificate: Some(b"a certificate".to_vec()),
        private_key: Some(b"a key".to_vec()),
        pkcs12: Some((b"an archive".to_vec(), "secret".into())),
        ..SignOptions::default()
    };
    let why = document()
        .save_signed(&path, "2.0", &SaveOptions::default(), &sign)
        .expect_err("two identities are refused")
        .to_string();
    assert!(why.contains("not both"), "{why}");
}

#[test]
fn a_password_is_not_printed_by_debug() {
    let options = fepdf_model::ingest::IngestionOptions {
        password: Some("hunter2".into()),
        ..Default::default()
    };
    assert!(!format!("{options:?}").contains("hunter2"), "{options:?}");
    let save = SaveOptions {
        password: Some("hunter2".into()),
        owner_password: Some("hunter3".into()),
        ..SaveOptions::default()
    };
    let printed = format!("{save:?}");
    assert!(!printed.contains("hunter2") && !printed.contains("hunter3"), "{printed}");
    let sign =
        SignOptions { pkcs12: Some((Vec::new(), "hunter2".into())), ..SignOptions::default() };
    assert!(!format!("{sign:?}").contains("hunter2"));
}

#[test]
fn two_recipient_identities_are_refused_when_opening() {
    // AE-8g: the archive was used and the certificate and key ignored. Refused before
    // either is decoded, so neither has to be real.
    let bytes = fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_string(),
    ]);
    let options = fepdf_model::ingest::IngestionOptions {
        recipient: Some((b"a certificate".to_vec(), b"a key".to_vec())),
        recipient_pkcs12: Some((b"an archive".to_vec(), "secret".into())),
        ..Default::default()
    };
    let why = PdfDocument::open_with_options(bytes.into(), &options)
        .err()
        .expect("two identities are refused")
        .to_string();
    assert!(why.contains("not both"), "{why}");
}
