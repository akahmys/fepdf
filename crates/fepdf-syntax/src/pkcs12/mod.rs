//! Reading a PKCS#12 (`.p12` / `.pfx`) archive with its password (RFC 7292, ROADMAP AD-3).
//!
//! Supports both modern PBES2 (`id-PBES2` with `id-PBKDF2` and AES-CBC or 3DES-CBC) and the
//! legacy PKCS#12 password-based encryption schemes (`pbeWithSHAAnd3-KeyTripleDES-CBC`,
//! `pbeWithSHAAnd40BitRC2-CBC`, `pbeWithSHAAnd128BitRC2-CBC`), checking `macData` before
//! touching any bag so a wrong password is refused by name.

mod ciphers;

use crate::{SyntaxError, SyntaxResult};
use ciphers::{
    HashKind, bmp_password, des_ede3_cbc_decrypt_padded, hmac, pbkdf2, pkcs12_kdf,
    rc2_cbc_decrypt_padded,
};
use cms::content_info::ContentInfo;
use der::asn1::{ObjectIdentifier, OctetString, SetOfVec};
use der::{Any, Decode, Encode};
use rsa::pkcs8::DecodePrivateKey;
use x509_cert::Certificate;
use x509_cert::attr::Attribute;
use x509_cert::spki::SubjectPublicKeyInfoOwned;

const OID_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const OID_ENCRYPTED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.6");
const OID_SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
const OID_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");

const OID_PBES2: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.5.13");
const OID_PBKDF2: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.5.12");
const OID_HMAC_SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.2.7");
const OID_HMAC_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.2.9");

const OID_AES128_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.2");
const OID_AES192_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.22");
const OID_AES256_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.42");
const OID_DES_EDE3_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.3.7");

const OID_PBE_SHA1_3DES: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.3");
const OID_PBE_SHA1_RC2_128: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.5");
const OID_PBE_SHA1_RC2_40: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.6");

const OID_KEY_BAG: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.1");
const OID_SHROUDED_KEY_BAG: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.2");
const OID_CERT_BAG: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.3");
const OID_SAFE_CONTENTS_BAG: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.6");
const OID_X509_CERT: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.22.1");
const OID_LOCAL_KEY_ID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.21");

fn crypto(message: impl Into<std::borrow::Cow<'static, str>>) -> SyntaxError {
    SyntaxError::Crypto(message.into())
}

#[derive(der::Sequence)]
struct Pfx {
    version: u8,
    auth_safe: ContentInfo,
    mac_data: Option<MacData>,
}

#[derive(der::Sequence)]
struct DigestInfo {
    digest_alg: spki::AlgorithmIdentifierOwned,
    digest: OctetString,
}

#[derive(der::Sequence)]
struct MacData {
    mac: DigestInfo,
    mac_salt: OctetString,
    iterations: Option<u32>,
}

#[derive(der::Sequence)]
struct EncryptedData {
    version: u8,
    encrypted_content_info: P7EncryptedContentInfo,
}

#[derive(der::Sequence)]
struct P7EncryptedContentInfo {
    content_type: ObjectIdentifier,
    content_enc_alg: spki::AlgorithmIdentifierOwned,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    encrypted_content: Option<OctetString>,
}

#[derive(der::Sequence)]
struct SafeBag {
    /// `bagId`.
    id: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT")]
    /// `bagValue`.
    value: Any,
    /// `bagAttributes`.
    attributes: Option<SetOfVec<Attribute>>,
}

#[derive(der::Sequence)]
struct CertBag {
    cert_id: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT")]
    cert_value: Any,
}

#[derive(der::Sequence)]
struct EncryptedPrivateKeyInfo {
    encryption_algorithm: spki::AlgorithmIdentifierOwned,
    encrypted_data: OctetString,
}

#[derive(der::Sequence)]
struct Pbes2Params {
    kdf: spki::AlgorithmIdentifierOwned,
    encryption: spki::AlgorithmIdentifierOwned,
}

#[derive(der::Sequence)]
struct Pbkdf2Params {
    salt: OctetString,
    iterations: u32,
    key_length: Option<u32>,
    prf: Option<spki::AlgorithmIdentifierOwned>,
}

#[derive(der::Sequence)]
struct Pkcs12PbeParams {
    salt: OctetString,
    iterations: u32,
}

struct ExtractedBags {
    keys: Vec<(Option<Vec<u8>>, rsa::RsaPrivateKey)>,
    certs: Vec<(Option<Vec<u8>>, Certificate)>,
}

/// Opens a PKCS#12 (`.p12` / `.pfx`) archive with `password`, returning its certificate and
/// matching RSA private key.
///
/// # Errors
/// If the bytes are not a valid PKCS#12 v3 archive, if `password` does not verify against the
/// archive's MAC, if a bag uses an unsupported cipher, or if no matching certificate and RSA
/// private key are present.
pub fn open(pfx_bytes: &[u8], password: &str) -> SyntaxResult<(Certificate, rsa::RsaPrivateKey)> {
    let pfx = Pfx::from_der(pfx_bytes)
        .map_err(|e| crypto(format!("not a valid PKCS#12 archive: {e}")))?;
    if pfx.version != 3 {
        return Err(crypto(format!(
            "PKCS#12 version is {}, and this reads version 3",
            pfx.version
        )));
    }
    if pfx.auth_safe.content_type != OID_DATA {
        return Err(crypto(format!(
            "PKCS#12 authSafe is {}, and this reads password-integrity mode (pkcs7-data)",
            pfx.auth_safe.content_type
        )));
    }
    let safe_octets: OctetString = pfx
        .auth_safe
        .content
        .decode_as()
        .map_err(|e| crypto(format!("PKCS#12 authSafe is not an octet string: {e}")))?;
    let mac_data = pfx.mac_data.ok_or_else(|| crypto("PKCS#12 archive carries no MAC"))?;
    let bmp_pass = verify_mac(&mac_data, safe_octets.as_bytes(), password)?;

    let safe_infos: Vec<ContentInfo> = Decode::from_der(safe_octets.as_bytes())
        .map_err(|e| crypto(format!("PKCS#12 AuthenticatedSafe is not valid DER: {e}")))?;
    let mut extracted = ExtractedBags { keys: Vec::new(), certs: Vec::new() };
    for info in &safe_infos {
        let bags_der = read_safe_content(info, password, &bmp_pass)?;
        let bags: Vec<SafeBag> = Decode::from_der(&bags_der)
            .map_err(|e| crypto(format!("PKCS#12 SafeContents is not valid DER: {e}")))?;
        collect_bags(&bags, password, &bmp_pass, 0, &mut extracted)?;
    }
    match_identity(extracted)
}

/// Checks `mac_data` over `safe_bytes` and returns the BMPString encoding of `password` that
/// matched (accounting for RFC 7292 Appendix B.1's two encodings of an empty password).
fn verify_mac(mac_data: &MacData, safe_bytes: &[u8], password: &str) -> SyntaxResult<Vec<u8>> {
    let hash = match mac_data.mac.digest_alg.oid {
        OID_SHA1 => HashKind::Sha1,
        OID_SHA256 => HashKind::Sha256,
        other => {
            return Err(crypto(format!("PKCS#12 MAC uses {other}, and this verifies SHA-1/256")));
        }
    };
    let iterations = mac_data.iterations.unwrap_or(1);
    let salt = mac_data.mac_salt.as_bytes();
    let expected = mac_data.mac.digest.as_bytes();

    let primary = bmp_password(password);
    let check = |bmp: &[u8]| -> Option<bool> {
        let key = pkcs12_kdf(hash, 3, salt, bmp, iterations, hash.output_len())?;
        Some(hmac(hash, &key, safe_bytes).as_slice() == expected)
    };
    if check(&primary) == Some(true) {
        return Ok(primary);
    }
    if password.is_empty() && check(&[]) == Some(true) {
        return Ok(Vec::new());
    }
    Err(crypto("wrong password for PKCS#12"))
}

fn read_safe_content(info: &ContentInfo, password: &str, bmp_pass: &[u8]) -> SyntaxResult<Vec<u8>> {
    if info.content_type == OID_DATA {
        let octets: OctetString = info.content.decode_as().map_err(|e| {
            crypto(format!("PKCS#12 SafeContents data is not an octet string: {e}"))
        })?;
        return Ok(octets.as_bytes().to_vec());
    }
    if info.content_type == OID_ENCRYPTED_DATA {
        let enc: EncryptedData = info
            .content
            .decode_as()
            .map_err(|e| crypto(format!("PKCS#12 EncryptedData is malformed: {e}")))?;
        let _ = enc.version;
        let _ = enc.encrypted_content_info.content_type;
        let ciphertext = enc
            .encrypted_content_info
            .encrypted_content
            .ok_or_else(|| crypto("PKCS#12 EncryptedData carries no ciphertext"))?;
        return decrypt_pbe(
            &enc.encrypted_content_info.content_enc_alg,
            ciphertext.as_bytes(),
            password,
            bmp_pass,
        );
    }
    Err(crypto(format!(
        "PKCS#12 AuthenticatedSafe carries {}, which is not supported",
        info.content_type
    )))
}

fn collect_bags(
    bags: &[SafeBag],
    password: &str,
    bmp_pass: &[u8],
    depth: usize,
    out: &mut ExtractedBags,
) -> SyntaxResult<()> {
    // Guard: depth > 8 refuses deeply nested safeContentsBag structures (Rule 6).
    if depth > 8 {
        return Err(crypto("PKCS#12 safeContentsBag nesting exceeds limit"));
    }
    for bag in bags {
        let key_id = local_key_id(bag.attributes.as_ref());
        if bag.id == OID_SHROUDED_KEY_BAG {
            let shrouded: EncryptedPrivateKeyInfo = bag
                .value
                .decode_as()
                .map_err(|e| crypto(format!("PKCS#12 shrouded key bag is malformed: {e}")))?;
            let pkcs8 = decrypt_pbe(
                &shrouded.encryption_algorithm,
                shrouded.encrypted_data.as_bytes(),
                password,
                bmp_pass,
            )?;
            let key = rsa::RsaPrivateKey::from_pkcs8_der(&pkcs8)
                .map_err(|e| crypto(format!("PKCS#12 private key is not a PKCS#8 RSA key: {e}")))?;
            out.keys.push((key_id, key));
        } else if bag.id == OID_KEY_BAG {
            let pkcs8 = bag
                .value
                .to_der()
                .map_err(|e| crypto(format!("PKCS#12 key bag is malformed: {e}")))?;
            let key = rsa::RsaPrivateKey::from_pkcs8_der(&pkcs8)
                .map_err(|e| crypto(format!("PKCS#12 private key is not a PKCS#8 RSA key: {e}")))?;
            out.keys.push((key_id, key));
        } else if bag.id == OID_CERT_BAG {
            if let Some(cert) = decode_cert_bag(&bag.value)? {
                out.certs.push((key_id, cert));
            }
        } else if bag.id == OID_SAFE_CONTENTS_BAG {
            let nested: Vec<SafeBag> = bag
                .value
                .decode_as()
                .map_err(|e| crypto(format!("PKCS#12 nested SafeContents is malformed: {e}")))?;
            collect_bags(&nested, password, bmp_pass, depth + 1, out)?;
        }
    }
    Ok(())
}

fn decode_cert_bag(bag_value: &Any) -> SyntaxResult<Option<Certificate>> {
    let cert_bag: CertBag =
        bag_value.decode_as().map_err(|e| crypto(format!("PKCS#12 CertBag is malformed: {e}")))?;
    if cert_bag.cert_id != OID_X509_CERT {
        return Ok(None);
    }
    let octets: OctetString = cert_bag
        .cert_value
        .decode_as()
        .map_err(|e| crypto(format!("PKCS#12 certificate value is not an octet string: {e}")))?;
    let cert = Certificate::from_der(octets.as_bytes())
        .map_err(|e| crypto(format!("PKCS#12 certificate is not valid X.509 DER: {e}")))?;
    Ok(Some(cert))
}

fn local_key_id(attrs: Option<&SetOfVec<Attribute>>) -> Option<Vec<u8>> {
    let attrs = attrs?;
    let attr = attrs.iter().find(|a| a.oid == OID_LOCAL_KEY_ID)?;
    let val = attr.values.as_slice().first()?;
    let octets: OctetString = val.decode_as().ok()?;
    Some(octets.as_bytes().to_vec())
}

fn decrypt_pbe(
    alg: &spki::AlgorithmIdentifierOwned,
    ciphertext: &[u8],
    password: &str,
    bmp_pass: &[u8],
) -> SyntaxResult<Vec<u8>> {
    let params = alg
        .parameters
        .as_ref()
        .ok_or_else(|| crypto(format!("PKCS#12 encryption {} carries no parameters", alg.oid)))?;
    if alg.oid == OID_PBES2 {
        let pbes2: Pbes2Params = params
            .decode_as()
            .map_err(|e| crypto(format!("PBES2 parameters are malformed: {e}")))?;
        return decrypt_pbes2(&pbes2, ciphertext, password);
    }
    let pbe: Pkcs12PbeParams = params
        .decode_as()
        .map_err(|e| crypto(format!("PKCS#12 PBE parameters are malformed: {e}")))?;
    decrypt_pkcs12_pbe(alg.oid, &pbe, ciphertext, bmp_pass)
}

fn decrypt_pbes2(pbes2: &Pbes2Params, ciphertext: &[u8], password: &str) -> SyntaxResult<Vec<u8>> {
    let enc_oid = pbes2.encryption.oid;
    let key_len = match enc_oid {
        OID_AES128_CBC => 16,
        OID_AES192_CBC => 24,
        OID_AES256_CBC => 32,
        OID_DES_EDE3_CBC => 24,
        other => return Err(crypto(format!("PBES2 cipher {other} is not supported"))),
    };
    let iv: OctetString = pbes2
        .encryption
        .parameters
        .as_ref()
        .ok_or_else(|| crypto("PBES2 cipher states no IV"))?
        .decode_as()
        .map_err(|e| crypto(format!("PBES2 IV is not an octet string: {e}")))?;
    let key = derive_pbes2_key(&pbes2.kdf, password, key_len)?;
    if enc_oid == OID_DES_EDE3_CBC {
        des_ede3_cbc_decrypt_padded(&key, iv.as_bytes(), ciphertext)
            .ok_or_else(|| crypto("PBES2 3DES bag did not decrypt"))
    } else {
        crate::security::aes_cbc_decrypt_padded(&key, iv.as_bytes(), ciphertext)
            .ok_or_else(|| crypto("PBES2 AES bag did not decrypt"))
    }
}

fn derive_pbes2_key(
    kdf: &spki::AlgorithmIdentifierOwned,
    password: &str,
    key_len: usize,
) -> SyntaxResult<Vec<u8>> {
    if kdf.oid != OID_PBKDF2 {
        return Err(crypto(format!(
            "PBES2 key derivation is {}, and this supports PBKDF2",
            kdf.oid
        )));
    }
    let kdf_params: Pbkdf2Params = kdf
        .parameters
        .as_ref()
        .ok_or_else(|| crypto("PBKDF2 carries no parameters"))?
        .decode_as()
        .map_err(|e| crypto(format!("PBKDF2 parameters are malformed: {e}")))?;
    let prf = match kdf_params.prf.as_ref().map(|a| a.oid) {
        None | Some(OID_HMAC_SHA1) => HashKind::Sha1,
        Some(OID_HMAC_SHA256) => HashKind::Sha256,
        Some(other) => {
            return Err(crypto(format!("PBKDF2 PRF is {other}, and this supports HMAC-SHA1/256")));
        }
    };
    pbkdf2(prf, password.as_bytes(), kdf_params.salt.as_bytes(), kdf_params.iterations, key_len)
        .ok_or_else(|| crypto("PBKDF2 key derivation failed"))
}

fn decrypt_pkcs12_pbe(
    oid: ObjectIdentifier,
    pbe: &Pkcs12PbeParams,
    ciphertext: &[u8],
    bmp_pass: &[u8],
) -> SyntaxResult<Vec<u8>> {
    let salt = pbe.salt.as_bytes();
    let iters = pbe.iterations;
    let iv = pkcs12_kdf(HashKind::Sha1, 2, salt, bmp_pass, iters, 8)
        .ok_or_else(|| crypto("PKCS#12 IV derivation failed"))?;
    if oid == OID_PBE_SHA1_3DES {
        let key = pkcs12_kdf(HashKind::Sha1, 1, salt, bmp_pass, iters, 24)
            .ok_or_else(|| crypto("PKCS#12 3DES key derivation failed"))?;
        return des_ede3_cbc_decrypt_padded(&key, &iv, ciphertext)
            .ok_or_else(|| crypto("PKCS#12 3DES bag did not decrypt"));
    }
    let (key_bytes, eff_bits) = match oid {
        OID_PBE_SHA1_RC2_40 => (5, 40),
        OID_PBE_SHA1_RC2_128 => (16, 128),
        other => return Err(crypto(format!("PKCS#12 PBE scheme {other} is not supported"))),
    };
    let key = pkcs12_kdf(HashKind::Sha1, 1, salt, bmp_pass, iters, key_bytes)
        .ok_or_else(|| crypto("PKCS#12 RC2 key derivation failed"))?;
    rc2_cbc_decrypt_padded(&key, eff_bits, &iv, ciphertext)
        .ok_or_else(|| crypto("PKCS#12 RC2 bag did not decrypt"))
}

fn match_identity(extracted: ExtractedBags) -> SyntaxResult<(Certificate, rsa::RsaPrivateKey)> {
    let (key_id, key) = extracted
        .keys
        .into_iter()
        .next()
        .ok_or_else(|| crypto("PKCS#12 archive contains no private key"))?;
    let wanted_spki =
        SubjectPublicKeyInfoOwned::from_key(key.to_public_key()).ok().and_then(|s| s.to_der().ok());
    if let Some(id) = &key_id
        && let Some((_, cert)) = extracted.certs.iter().find(|(cid, _)| cid.as_ref() == Some(id))
    {
        return Ok((cert.clone(), key));
    }
    if let Some(spki) = &wanted_spki
        && let Some((_, cert)) = extracted.certs.iter().find(|(_, c)| {
            c.tbs_certificate.subject_public_key_info.to_der().ok().as_ref() == Some(spki)
        })
    {
        return Ok((cert.clone(), key));
    }
    Err(crypto("PKCS#12 archive contains no certificate matching its private key"))
}

#[cfg(test)]
mod tests {
    use crate::cms::{
        RecipientIdentity, SigningIdentity, digest, open_envelope, seal_envelope, sign_detached,
        verify_detached,
    };
    use std::process::Command;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "a test reads as one scenario, from its setup to its assertions"
    )]
    fn modern_and_legacy_pkcs12_sign_and_decrypt_and_refuse_wrong_password_by_name() {
        let dir = std::env::temp_dir().join(format!("fepdf_p12_{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("the last run's scratch removed");
        }
        std::fs::create_dir_all(&dir).expect("temp dir");

        let key_pem = dir.join("key.pem");
        let cert_pem = dir.join("cert.pem");
        let cert_der = dir.join("cert.der");
        let modern_p12 = dir.join("modern.p12");
        let legacy_p12 = dir.join("legacy.p12");

        let req = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:1024",
                "-keyout",
                key_pem.to_str().unwrap(),
                "-out",
                cert_pem.to_str().unwrap(),
                "-days",
                "1",
                "-nodes",
                "-subj",
                "/CN=PKCS12 Test Signer",
            ])
            .output()
            .expect("openssl req");
        assert!(req.status.success(), "{}", String::from_utf8_lossy(&req.stderr));

        let x509 = Command::new("openssl")
            .args([
                "x509",
                "-in",
                cert_pem.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                cert_der.to_str().unwrap(),
            ])
            .output()
            .expect("openssl x509");
        assert!(x509.status.success());

        for (out, extra) in [(&modern_p12, &[][..]), (&legacy_p12, &["-legacy"][..])] {
            let mut cmd = Command::new("openssl");
            cmd.arg("pkcs12").arg("-export");
            cmd.args(extra);
            cmd.args([
                "-in",
                cert_pem.to_str().unwrap(),
                "-inkey",
                key_pem.to_str().unwrap(),
                "-passout",
                "pass:correct-horse",
                "-out",
                out.to_str().unwrap(),
            ]);
            let status = cmd.output().expect("openssl pkcs12");
            assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        }

        let cert_bytes = std::fs::read(&cert_der).expect("cert.der");
        let envelope = seal_envelope(&[0x42; 20], -4, &cert_bytes).expect("envelope");

        for p12_path in [&modern_p12, &legacy_p12] {
            let pfx = std::fs::read(p12_path).expect("p12 bytes");

            let wrong = SigningIdentity::from_pkcs12(&pfx, "wrong-battery")
                .err()
                .expect("wrong password must be refused");
            assert!(
                wrong.to_string().contains("wrong password"),
                "wrong password refusal must name why: {wrong}"
            );

            let signer =
                SigningIdentity::from_pkcs12(&pfx, "correct-horse").expect("valid PKCS#12 signer");
            assert_eq!(signer.common_name().as_deref(), Some("PKCS12 Test Signer"));
            let data = b"signed by a PKCS#12 identity";
            let cms_der = sign_detached(&digest(&[data]), &signer).expect("CMS signature");
            let verified = verify_detached(&cms_der, &digest(&[data])).expect("verifies");
            assert_eq!(verified.signer.as_deref(), Some("PKCS12 Test Signer"));

            let recipient = RecipientIdentity::from_pkcs12(&pfx, "correct-horse")
                .expect("valid PKCS#12 recipient");
            let opened = open_envelope(&envelope, &recipient)
                .expect("envelope decrypts")
                .expect("addressed to us");
            assert_eq!(opened.seed, vec![0x42; 20]);
            assert_eq!(opened.permissions, Some(-4));
        }

        std::fs::remove_dir_all(&dir).expect("the scratch removed");
    }
}
