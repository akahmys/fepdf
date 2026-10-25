//! Signing and decrypting with a PKCS#12 (`.p12` / `.pfx`) identity on the CLI (ROADMAP AD-3).
//!
//! `openssl pkcs12 -export` writes PBES2 (`id-PBKDF2` + AES-CBC + SHA-256 MAC) by default
//! and 3DES-CBC + RC2-40-CBC + SHA-1 MAC under `-legacy`. Both must sign a document that
//! `openssl cms -verify` accepts, open a certificate-encrypted document (7.6.5), and refuse
//! a wrong password by name.

use std::path::{Path, PathBuf};
use std::process::Command;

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
}

fn one_page_saying(words: &str) -> Vec<u8> {
    let stream = format!("BT /F1 18 Tf 20 100 Td ({words}) Tj ET");
    fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>",
        &format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ])
}

fn s(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

fn run_cmd(program: &str, args: &[&str]) {
    let out = Command::new(program).args(args).output().expect("command runs");
    assert!(
        out.status.success(),
        "{program} {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn fepdf_ok(args: &[&str]) -> String {
    let out =
        Command::new(env!("CARGO_BIN_EXE_fepdf")).args(args).output().expect("the binary starts");
    assert!(
        out.status.success(),
        "fepdf {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fepdf_refused(args: &[&str]) -> String {
    let out =
        Command::new(env!("CARGO_BIN_EXE_fepdf")).args(args).output().expect("the binary starts");
    assert!(!out.status.success(), "fepdf {args:?} succeeded");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Pulls the signed byte ranges and the DER CMS signature out of `signed.pdf` and asks
/// `openssl cms -verify` whether the signature verifies against `cert.pem`.
#[expect(
    clippy::too_many_lines,
    reason = "a test reads as one scenario, from its setup to its assertions"
)]
fn verify_with_openssl_cms(dir: &Path, signed_pdf: &Path, cert_pem: &Path, tag: &str) {
    let pdf = std::fs::read(signed_pdf).expect("signed pdf read");
    let text = String::from_utf8_lossy(&pdf);
    let after = text.split("/ByteRange").nth(1).expect("/ByteRange present");
    let inside =
        after.split('[').nth(1).and_then(|s| s.split(']').next()).expect("/ByteRange array");
    let nums: Vec<usize> = inside.split_whitespace().map(|n| n.parse().expect("integer")).collect();
    let [a, b, c, d] = nums.as_slice() else { panic!("expected 4 numbers: {nums:?}") };
    assert_eq!(*a, 0);
    assert_eq!(c + d, pdf.len());

    let gap = &pdf[a + b..*c];
    assert!(gap.starts_with(b"<") && gap.ends_with(b">"));
    let hex = std::str::from_utf8(&gap[1..gap.len() - 1]).expect("hex ascii");
    let padded: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex byte"))
        .collect();
    let der_len = if padded[1] < 0x80 {
        2 + usize::from(padded[1])
    } else {
        let count = usize::from(padded[1] & 0x7f);
        let mut len = 0usize;
        for &byte in &padded[2..2 + count] {
            len = (len << 8) | usize::from(byte);
        }
        2 + count + len
    };

    let content_path = dir.join(format!("{tag}.content"));
    let der_path = dir.join(format!("{tag}.der"));
    let mut signed_bytes = Vec::with_capacity(b + d);
    signed_bytes.extend_from_slice(&pdf[*a..a + b]);
    signed_bytes.extend_from_slice(&pdf[*c..c + d]);
    std::fs::write(&content_path, &signed_bytes).expect("content written");
    std::fs::write(&der_path, &padded[..der_len]).expect("der written");

    run_cmd(
        "openssl",
        &[
            "cms",
            "-verify",
            "-binary",
            "-inform",
            "der",
            "-in",
            s(&der_path),
            "-content",
            s(&content_path),
            "-certfile",
            s(cert_pem),
            "-CAfile",
            s(cert_pem),
            "-no_check_time",
            "-partial_chain",
            "-out",
            "/dev/null",
        ],
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "a test reads as one scenario, from its setup to its assertions"
)]
fn modern_and_legacy_pkcs12_sign_for_openssl_cms_verify_and_decrypt_and_refuse_wrong_password() {
    let dir = Scratch::new("pkcs12_cli");
    let input = dir.file("in.pdf", &one_page_saying("SEALED BY PKCS12"));
    let key_pem = dir.0.join("key.pem");
    let cert_pem = dir.0.join("cert.pem");
    let cert_der = dir.0.join("cert.der");
    let modern_p12 = dir.0.join("modern.p12");
    let legacy_p12 = dir.0.join("legacy.p12");

    run_cmd(
        "openssl",
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            s(&key_pem),
            "-out",
            s(&cert_pem),
            "-days",
            "1",
            "-nodes",
            "-subj",
            "/CN=PKCS12 Signer/O=fepdf",
        ],
    );
    run_cmd("openssl", &["x509", "-in", s(&cert_pem), "-outform", "der", "-out", s(&cert_der)]);
    run_cmd(
        "openssl",
        &[
            "pkcs12",
            "-export",
            "-inkey",
            s(&key_pem),
            "-in",
            s(&cert_pem),
            "-out",
            s(&modern_p12),
            "-passout",
            "pass:modern-secret",
        ],
    );
    run_cmd(
        "openssl",
        &[
            "pkcs12",
            "-export",
            "-legacy",
            "-inkey",
            s(&key_pem),
            "-in",
            s(&cert_pem),
            "-out",
            s(&legacy_p12),
            "-passout",
            "pass:legacy-secret",
        ],
    );

    for (tag, p12, pw) in
        [("modern", &modern_p12, "modern-secret"), ("legacy", &legacy_p12, "legacy-secret")]
    {
        let signed = dir.0.join(format!("signed-{tag}.pdf"));
        fepdf_ok(&[
            "publish",
            "sign",
            s(&input),
            s(&signed),
            "--pkcs12",
            s(p12),
            "--pkcs12-password",
            pw,
            "--reason",
            tag,
        ]);
        verify_with_openssl_cms(&dir.0, &signed, &cert_pem, tag);
        let verdict = fepdf_ok(&["publish", "verify-signature", s(&signed)]);
        assert!(verdict.contains(": verifies"), "{tag}: {verdict}");

        let bad_out = dir.0.join(format!("bad-{tag}.pdf"));
        let why = fepdf_refused(&[
            "publish",
            "sign",
            s(&input),
            s(&bad_out),
            "--pkcs12",
            s(p12),
            "--pkcs12-password",
            "wrong-password",
        ]);
        assert!(why.contains("wrong password"), "{tag} wrong password message: {why}");
        assert!(!bad_out.exists(), "a refused sign writes nothing");
    }

    // Encrypt to the recipient's certificate and open with both modern and legacy PKCS#12.
    let encrypted = dir.0.join("encrypted.pdf");
    fepdf_ok(&["publish", "upgrade", s(&input), s(&encrypted), "--encrypt-to", s(&cert_der)]);
    for (p12, pw) in [(&modern_p12, "modern-secret"), (&legacy_p12, "legacy-secret")] {
        let extracted = fepdf_ok(&[
            "inspect",
            "text",
            s(&encrypted),
            "--recipient-pkcs12",
            s(p12),
            "--password",
            pw,
        ]);
        assert!(extracted.contains("SEALED BY PKCS12"), "{extracted}");

        let why = fepdf_refused(&[
            "inspect",
            "text",
            s(&encrypted),
            "--recipient-pkcs12",
            s(p12),
            "--password",
            "not-the-password",
        ]);
        assert!(why.contains("wrong password"), "decrypt wrong password message: {why}");
    }
}
