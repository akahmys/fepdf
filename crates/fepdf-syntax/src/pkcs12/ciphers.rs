//! Key derivation, MAC and legacy block ciphers for PKCS#12 (RFC 7292, RFC 8018, RFC 2268).
//!
//! **The primitives are RustCrypto's** — `hmac`, `pbkdf2`, `cbc`, `des` and `rc2`, pure
//! Rust under MIT or Apache-2.0, so neither Rule 9 nor Rule 16 is in question. Only the
//! PKCS#12 key derivation of RFC 7292 Appendix B is written here, because nothing in the
//! tree provides it, and it is held to vectors `openssl kdf … PKCS12KDF` computes.
//! Triple-DES and RC2 are used only to *read* what `openssl pkcs12 -export -legacy`
//! writes (ROADMAP AD-3), never to write anything.

use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockCipher, BlockDecryptMut, InnerIvInit, KeyInit, KeyIvInit};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Past this many iterations a file is refused rather than ground through: the count is
/// the file's to choose, and one in the billions is a way to hang whoever opens it.
pub(super) const MAX_ITERATIONS: u32 = 10_000_000;

/// Which hash function a key derivation or HMAC uses.
#[derive(Clone, Copy)]
pub(super) enum HashKind {
    Sha1,
    Sha256,
}

impl HashKind {
    /// Output width in bytes (`u` in RFC 7292 Appendix B.2).
    pub(super) const fn output_len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }

    fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => Sha1::digest(data).to_vec(),
            Self::Sha256 => Sha256::digest(data).to_vec(),
        }
    }
}

/// HMAC (RFC 2104) over `data` with `key`.
pub(super) fn hmac(hash: HashKind, key: &[u8], data: &[u8]) -> Vec<u8> {
    fn with<M: Mac + KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
        // HMAC takes a key of any length, so this cannot fail.
        <M as KeyInit>::new_from_slice(key)
            .map(|mac| mac.chain_update(data).finalize().into_bytes().to_vec())
            .unwrap_or_default()
    }
    match hash {
        HashKind::Sha1 => with::<Hmac<Sha1>>(key, data),
        HashKind::Sha256 => with::<Hmac<Sha256>>(key, data),
    }
}

/// PBKDF2 (RFC 8018 §5.2) with HMAC-`prf`; `None` for a count outside the bound.
pub(super) fn pbkdf2(
    prf: HashKind,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    dk_len: usize,
) -> Option<Vec<u8>> {
    if iterations == 0 || iterations > MAX_ITERATIONS || dk_len == 0 {
        return None;
    }
    let mut out = vec![0u8; dk_len];
    match prf {
        HashKind::Sha1 => pbkdf2::pbkdf2_hmac::<Sha1>(password, salt, iterations, &mut out),
        HashKind::Sha256 => pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, iterations, &mut out),
    }
    Some(out)
}

/// Encodes `password` as a null-terminated UTF-16BE `BMPString` (RFC 7292 Appendix B.1).
pub(super) fn bmp_password(password: &str) -> Vec<u8> {
    let mut out: Vec<u8> = password.encode_utf16().flat_map(u16::to_be_bytes).collect();
    out.extend_from_slice(&[0, 0]);
    out
}

/// PKCS#12 general-method key derivation (RFC 7292 Appendix B.2), where `v = 64`. `id` is 1
/// for a key, 2 for an IV and 3 for a MAC key; `None` for a count outside the bound.
pub(super) fn pkcs12_kdf(
    hash: HashKind,
    id: u8,
    salt: &[u8],
    bmp_pass: &[u8],
    iterations: u32,
    n: usize,
) -> Option<Vec<u8>> {
    const V: usize = 64;
    if iterations == 0 || iterations > MAX_ITERATIONS || n == 0 {
        return None;
    }
    let d = [id; V];
    let mut i_buf = repeat_to_multiple(salt, V);
    i_buf.extend_from_slice(&repeat_to_multiple(bmp_pass, V));
    let mut out = Vec::with_capacity(n + hash.output_len());
    while out.len() < n {
        let mut a_in = Vec::with_capacity(V + i_buf.len());
        a_in.extend_from_slice(&d);
        a_in.extend_from_slice(&i_buf);
        let mut a = hash.digest(&a_in);
        for _ in 1..iterations {
            a = hash.digest(&a);
        }
        out.extend_from_slice(&a);
        let b: Vec<u8> = a.iter().copied().cycle().take(V).collect();
        for ij in i_buf.as_chunks_mut::<V>().0 {
            add_one_plus(ij, &b);
        }
    }
    out.truncate(n);
    Some(out)
}

/// `ij = (ij + b + 1) mod 2^(8v)`, both big-endian.
fn add_one_plus(ij: &mut [u8], b: &[u8]) {
    let mut carry = 1u16;
    for (ij_byte, &b_byte) in ij.iter_mut().rev().zip(b.iter().rev()) {
        let [high, low] = (u16::from(*ij_byte) + u16::from(b_byte) + carry).to_be_bytes();
        *ij_byte = low;
        carry = u16::from(high);
    }
}

fn repeat_to_multiple(slice: &[u8], v: usize) -> Vec<u8> {
    if slice.is_empty() {
        return Vec::new();
    }
    let len = v * slice.len().div_ceil(v);
    slice.iter().copied().cycle().take(len).collect()
}

/// Decrypts in CBC mode and strips the PKCS#7 padding; `None` where the padding is wrong,
/// which is what a wrong key gives.
fn open<C: BlockCipher + BlockDecryptMut>(
    opener: cbc::Decryptor<C>,
    data: &[u8],
) -> Option<Vec<u8>> {
    let mut buffer = data.to_vec();
    opener.decrypt_padded_mut::<Pkcs7>(&mut buffer).ok().map(<[u8]>::to_vec)
}

/// Triple-DES (`des-EDE3-CBC`) decryption with PKCS#7 padding.
pub(super) fn des_ede3_cbc_decrypt_padded(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    open(cbc::Decryptor::<des::TdesEde3>::new_from_slices(key, iv).ok()?, data)
}

/// RC2-CBC decryption (RFC 2268) with `effective_bits` (`T1`) and PKCS#7 padding.
pub(super) fn rc2_cbc_decrypt_padded(
    key: &[u8],
    effective_bits: usize,
    iv: &[u8],
    data: &[u8],
) -> Option<Vec<u8>> {
    if key.is_empty() || effective_bits == 0 || effective_bits > 1024 {
        return None;
    }
    let cipher = rc2::Rc2::new_with_eff_key_len(key, effective_bits);
    open(cbc::Decryptor::<rc2::Rc2>::inner_iv_slice_init(cipher, iv).ok()?, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("hex")
            })
            .collect()
    }

    /// Appendix B.2 against `openssl kdf -kdfopt hexpass:<BMPString> … PKCS12KDF`. The first
    /// two are also Bouncy Castle's published vectors; the last is a SHA-256 MAC key, which
    /// is what OpenSSL 3 and later key a `.p12`'s MAC with.
    #[test]
    fn the_key_derivation_matches_openssl() {
        let cases: [(HashKind, &str, &str, u8, u32, &str); 4] = [
            (
                HashKind::Sha1,
                "smeg",
                "0A58CF64530D823F",
                1,
                1,
                "8AAAE6297B6CB04642AB5B077851284EB7128F1A2A7FBCA3",
            ),
            (HashKind::Sha1, "smeg", "0A58CF64530D823F", 2, 1, "79993DFE048D3B76"),
            (
                HashKind::Sha1,
                "queeg",
                "05DEC959ACFF72F7",
                1,
                1000,
                "ED2034E36328830FF09DF1E1A07DD357185DAC0D4F9EB3D4",
            ),
            (
                HashKind::Sha256,
                "secret",
                "0102030405060708",
                3,
                2048,
                "F5482FD03F702689B4E96CBBEA867C6B16E5BDA934929F2ECAF4DA9E1C67BE8F",
            ),
        ];
        for (hash, password, salt, id, iterations, expected) in cases {
            let expected = hex(expected);
            let got = pkcs12_kdf(
                hash,
                id,
                &hex(salt),
                &bmp_password(password),
                iterations,
                expected.len(),
            );
            assert_eq!(got, Some(expected), "{password} id {id}");
        }
    }

    #[test]
    fn the_password_is_a_terminated_big_endian_bmp_string() {
        assert_eq!(bmp_password("ab"), [0, b'a', 0, b'b', 0, 0]);
        assert_eq!(bmp_password("鍵"), [0x93, 0x75, 0, 0]);
    }

    #[test]
    fn an_iteration_count_outside_the_bound_is_refused() {
        let bmp = bmp_password("x");
        assert!(pkcs12_kdf(HashKind::Sha1, 1, &[1], &bmp, MAX_ITERATIONS + 1, 8).is_none());
        assert!(pkcs12_kdf(HashKind::Sha1, 1, &[1], &bmp, 0, 8).is_none());
        assert!(pbkdf2(HashKind::Sha256, b"x", &[1], MAX_ITERATIONS + 1, 32).is_none());
    }
}
