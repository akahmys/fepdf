//! Encryption and decryption of PDF strings and streams (ISO 32000-2 Clause 7.6).

use crate::{SyntaxError, SyntaxResult};
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes128, Aes256, Block};
use md5;
use sha2::{Digest, Sha256};

/// The 32-byte padding string of ISO 32000-2, Table 24.
const PAD: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
    0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

/// XORs `other` into `block`, byte by byte: the chaining step of CBC (7.6.3.2).
fn xor_into(block: &mut [u8; 16], other: &[u8; 16]) {
    for (byte, chained) in block.iter_mut().zip(other) {
        *byte ^= chained;
    }
}

/// A password padded or cut to 32 bytes with the standard's padding string: Algorithm 2
/// step (a), which Algorithm 3 takes the owner password through as well.
fn padded_password(password: &[u8]) -> [u8; 32] {
    let mut pad = PAD;
    for (slot, byte) in pad.iter_mut().zip(password.iter().chain(PAD.iter())) {
        *slot = *byte;
    }
    pad
}

/// RC4, as clause 7.6.3.2 requires for the standard handler's earlier revisions.
///
/// Written out because no crate in this workspace provides it and the algorithm is
/// twenty lines. It is used here to *validate* a password — recomputing `/U` and
/// comparing — which is a check the standard specifies, not a security choice.
fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    // Indices are `u8`, so adding them wraps at 256 as the algorithm's `mod 256` does,
    // and every one of them is inside the 256-entry state.
    let mut s: [u8; 256] = core::array::from_fn(|i| u8::try_from(i).unwrap_or(0));
    let at = |s: &[u8; 256], k: u8| s.get(usize::from(k)).copied().unwrap_or(0);
    let mut j = 0u8;
    for (i, &k) in (0..=255u8).zip(key.iter().cycle()) {
        j = j.wrapping_add(at(&s, i)).wrapping_add(k);
        s.swap(usize::from(i), usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|&byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(at(&s, i));
            s.swap(usize::from(i), usize::from(j));
            byte ^ at(&s, at(&s, i).wrapping_add(at(&s, j)))
        })
        .collect()
}

/// The `/Encrypt` values an AES-256 document derives its key from (7.6.4.4).
#[derive(Debug, Clone)]
pub struct AesV5Spec<'a> {
    /// `/U`: 32-byte hash, 8-byte validation salt, 8-byte key salt.
    pub u: &'a [u8],
    /// `/UE`: the file key, wrapped under the user password.
    pub ue: &'a [u8],
    /// `/O`, laid out like `/U` but hashed with the 48-byte `/U` appended.
    pub o: &'a [u8],
    /// `/OE`: the file key, wrapped under the owner password.
    pub oe: &'a [u8],
    /// `/R`: 5 for the Adobe extension, 6 for what PDF 2.0 standardised.
    pub revision: i32,
    /// `/EncryptMetadata`.
    pub encrypt_metadata: bool,
}

/// The hash Algorithm 2.A calls for at this revision.
///
/// Revision 5 is Adobe's original extension and hashes once. Revision 6 is what ISO
/// 32000-2 standardised and runs Algorithm 2.B, which exists so the derivation cannot
/// be parallelised: each round picks its next hash function from the round before.
fn hash_2a(revision: i32, password: &[u8], salt: &[u8], udata: &[u8]) -> Vec<u8> {
    let mut first = Sha256::new();
    first.update(password);
    first.update(salt);
    first.update(udata);
    let seed: [u8; 32] = first.finalize().into();
    if revision < 6 {
        return seed.to_vec();
    }
    hash_2b(password, udata, seed)
}

/// Algorithm 2.B, 7.6.4.3.4, transcribed from the clause.
fn hash_2b(password: &[u8], udata: &[u8], seed: [u8; 32]) -> Vec<u8> {
    let mut k: Vec<u8> = seed.to_vec();
    let mut round: u64 = 0;
    loop {
        // (a) K1 is 64 repetitions of the password, K, and — only when checking an
        // owner password — the 48-byte /U.
        let mut k1 = Vec::with_capacity(64 * (password.len() + k.len() + udata.len()));
        for _ in 0..64 {
            k1.extend_from_slice(password);
            k1.extend_from_slice(&k);
            k1.extend_from_slice(udata);
        }

        // (b) AES-128 in CBC with no padding, keyed and initialised by the halves of K.
        let (Some(key), Some(iv)) = (k.get(..16), k.get(16..32)) else { return k };
        let Some(e) = aes128_cbc_encrypt_no_padding(key, iv, &k1) else {
            return k;
        };

        // (c) The first 16 bytes of E as a big-endian integer, modulo 3. 256 is 1 mod 3,
        // so the byte sum has the same remainder and needs no wide arithmetic.
        let remainder = e.iter().take(16).map(|b| u32::from(*b)).sum::<u32>() % 3;
        k = match remainder {
            0 => Sha256::digest(&e).to_vec(),
            1 => sha2::Sha384::digest(&e).to_vec(),
            _ => sha2::Sha512::digest(&e).to_vec(),
        };

        round += 1;
        // (e), (f): from round 64, stop once the last byte of E is at most round - 32.
        if round >= 64 && e.last().is_some_and(|&last| u64::from(last) <= round - 32) {
            k.truncate(32);
            return k;
        }
    }
}

/// AES-128 CBC encryption with no padding, for Algorithm 2.B step (b).
fn aes128_cbc_encrypt_no_padding(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let cipher = Aes128::new_from_slice(key).ok()?;
    let mut previous: [u8; 16] = iv.try_into().ok()?;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        for ((slot, byte), prev) in block.iter_mut().zip(chunk).zip(&previous) {
            *slot = byte ^ prev;
        }
        cipher.encrypt_block(Block::from_mut_slice(&mut block));
        previous = block;
        out.extend_from_slice(&block);
    }
    Some(out)
}

/// AES-256 CBC decryption with a zero initialisation vector and no padding, which is
/// how `/UE` and `/OE` wrap the file key (2.A steps (d) and (e)).
fn aes256_cbc_decrypt_no_padding(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let cipher = Aes256::new_from_slice(key).ok()?;
    let mut previous = [0u8; 16];
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block: [u8; 16] = chunk.try_into().ok()?;
        let saved = block;
        cipher.decrypt_block(Block::from_mut_slice(&mut block));
        xor_into(&mut block, &previous);
        previous = saved;
        out.extend_from_slice(&block);
    }
    Some(out)
}

/// AES-256 CBC encryption with a zero initialisation vector and no padding: the
/// direction Algorithms 8(b) and 9(b) wrap the file key in.
fn aes256_cbc_encrypt_no_padding(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if !data.len().is_multiple_of(16) {
        return None;
    }
    let cipher = Aes256::new_from_slice(key).ok()?;
    let mut previous = [0u8; 16];
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        for ((slot, byte), prev) in block.iter_mut().zip(chunk).zip(&previous) {
            *slot = byte ^ prev;
        }
        cipher.encrypt_block(Block::from_mut_slice(&mut block));
        previous = block;
        out.extend_from_slice(&block);
    }
    Some(out)
}

/// AES-256 ECB decryption, which `/Perms` uses (2.A step (f)).
fn aes256_ecb_decrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = Aes256::new_from_slice(key).ok()?;
    let mut block: [u8; 16] = data.get(..16)?.try_into().ok()?;
    cipher.decrypt_block(Block::from_mut_slice(&mut block));
    Some(block.to_vec())
}

/// AES CBC decryption with an explicit initialisation vector and PKCS#7 padding.
///
/// Separate from [`SecurityHandler::decrypt_with_key`], which takes its IV from the
/// first sixteen bytes of the data as PDF streams carry it. A CMS envelope puts the IV
/// in the algorithm parameters instead, so the two cannot share a signature without one
/// of them lying about where the IV came from.
pub(crate) fn aes_cbc_decrypt_padded(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return None;
    }
    let mut previous: [u8; 16] = iv.try_into().ok()?;
    let mut out = Vec::with_capacity(data.len());
    let decrypt: Box<dyn Fn(&mut [u8; 16])> = match key.len() {
        16 => {
            let c = Aes128::new_from_slice(key).ok()?;
            Box::new(move |b| c.decrypt_block(Block::from_mut_slice(b)))
        }
        24 => {
            let c = aes::Aes192::new_from_slice(key).ok()?;
            Box::new(move |b| c.decrypt_block(Block::from_mut_slice(b)))
        }
        32 => {
            let c = Aes256::new_from_slice(key).ok()?;
            Box::new(move |b| c.decrypt_block(Block::from_mut_slice(b)))
        }
        _ => return None,
    };
    for chunk in data.chunks(16) {
        let mut block: [u8; 16] = chunk.try_into().ok()?;
        let saved = block;
        decrypt(&mut block);
        xor_into(&mut block, &previous);
        previous = saved;
        out.extend_from_slice(&block);
    }
    // PKCS#7: the last byte says how many were added, and all of them say it.
    let pad = *out.last()? as usize;
    if pad == 0
        || pad > 16
        || pad > out.len()
        || !out.get(out.len() - pad..).is_some_and(|tail| tail.iter().all(|&b| b as usize == pad))
    {
        return None;
    }
    out.truncate(out.len() - pad);
    Some(out)
}

/// AES-256 ECB encryption, the direction Algorithm 10 builds `/Perms` in.
fn aes256_ecb_encrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = Aes256::new_from_slice(key).ok()?;
    let mut block: [u8; 16] = data.get(..16)?.try_into().ok()?;
    cipher.encrypt_block(Block::from_mut_slice(&mut block));
    Some(block.to_vec())
}

/// The `/Encrypt` entries a newly encrypted document has to carry.
///
/// These are the handler's public half: without them no reader can recover the key,
/// and the handler itself holds the key, which must not be written anywhere. Keeping
/// them apart is why this is a separate type rather than fields on the handler.
#[derive(Debug, Clone)]
pub struct EncryptionArtifacts {
    /// `/U`: 32-byte validation hash, 8-byte validation salt, 8-byte key salt.
    pub u: Vec<u8>,
    /// `/UE`: the file key wrapped under the user password.
    pub ue: Vec<u8>,
    /// `/O`: like `/U`, hashed with the 48-byte `/U` appended.
    pub o: Vec<u8>,
    /// `/OE`: the file key wrapped under the owner password.
    pub oe: Vec<u8>,
    /// `/Perms`: `/P` encrypted under the file key, so that editing `/P` is detectable.
    pub perms: Vec<u8>,
    /// `/P`, as the signed 32-bit value 7.6.4.2 defines.
    pub permissions: i32,
    /// `/EncryptMetadata`.
    pub encrypt_metadata: bool,
}

/// Algorithm 10: the `/Perms` block, which is `/P` under the file key.
///
/// The four random bytes at the end are required by the algorithm, and they are the
/// reason `/Perms` is not a constant for a given `/P` and key.
fn perms_block(file_key: &[u8], permissions: i32, encrypt_metadata: bool) -> SyntaxResult<Vec<u8>> {
    use rand::RngCore;
    let mut block = [0u8; 16];
    block[..4].copy_from_slice(&permissions.cast_unsigned().to_le_bytes());
    block[4..8].copy_from_slice(&[0xFF; 4]);
    block[8] = if encrypt_metadata { b'T' } else { b'F' };
    block[9..12].copy_from_slice(b"adb");
    rand::thread_rng().fill_bytes(&mut block[12..16]);
    aes256_ecb_encrypt(file_key, &block)
        .ok_or_else(|| SyntaxError::Crypto("could not encrypt /Perms".into()))
}

/// A security handler for PDF encryption.
#[derive(Clone)]
pub struct SecurityHandler {
    encryption_key: Vec<u8>,
    revision: i32,
    is_aes: bool,
    encrypt_metadata: bool,
    access: Access,
}

/// Which password authenticated, which is what decides whether `/P` applies.
///
/// 7.6.4.1: opening with the owner password "should allow full (owner) access",
/// while opening with the user password — or with the default empty one — allows
/// operations "according to the user access permissions". A processor that does not
/// know which it holds cannot honour either sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The user password, or the default empty one. `/P` addresses this party.
    User,
    /// The owner password. `/P` does not restrict it.
    Owner,
}

/// Which cipher the standard security handler applies to strings and streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cipher {
    /// RC4, for `/V` 1 and 2, and for `/V 4` under `/CFM /V2`.
    Rc4,
    /// AES in CBC mode, for `/CFM /AESV2` and `/AESV3`.
    Aes,
}

/// The `/Encrypt` dictionary values the standard handler derives its key from.
///
/// A struct rather than nine arguments, because they arrive together, from one
/// dictionary, and getting two of them the same type in the wrong order is a defect
/// with no compiler to catch it.
#[derive(Debug, Clone)]
pub struct StandardSpec<'a> {
    /// `/O`.
    pub owner: &'a [u8],
    /// `/P`, as the signed 32-bit value 7.6.4.2 defines.
    pub permissions: i32,
    /// The first element of the trailer's `/ID`.
    pub file_id: &'a [u8],
    /// `/EncryptMetadata`, which defaults to true.
    pub encrypt_metadata: bool,
    /// `/R`.
    pub revision: i32,
    /// `/Length` in **bytes**: 5 for the 40-bit default of `/V 1`, `/Length / 8` else.
    pub key_len: usize,
    /// From `/CFM` where a crypt filter is present, [`Cipher::Rc4`] otherwise.
    ///
    /// Independent of `/V`: reading the cipher from `/V` alone takes `/V 4 /CFM /V2`
    /// for AES, and that file is RC4.
    pub cipher: Cipher,
}

impl SecurityHandler {
    /// Creates a handler for the standard security handler's password revisions.
    pub fn new_standard(user_password: &str, spec: &StandardSpec<'_>) -> SyntaxResult<Self> {
        if !(1..=16).contains(&spec.key_len) {
            return Err(SyntaxError::Crypto(
                format!(
                    "key length {} is outside the 40..128-bit range 7.6.4.2 allows",
                    spec.key_len
                )
                .into(),
            ));
        }
        Ok(Self {
            encryption_key: Self::derive_file_key(user_password, spec),
            revision: spec.revision,
            is_aes: spec.cipher == Cipher::Aes,
            encrypt_metadata: spec.encrypt_metadata,
            // Revisions 4 and earlier authenticate separately, through
            // `user_password_matches`; until that runs this is the assumption that
            // restricts rather than the one that does not.
            access: Access::User,
        })
    }

    /// Creates a handler for AES-128 (`/V 4`, `/R 4`, `/CFM /AESV2`).
    pub fn new_v4(
        user_password: &str,
        o_string: &[u8],
        _u_string: &[u8],
        p_value: i32,
        file_id: &[u8],
        encrypt_metadata: bool,
    ) -> SyntaxResult<Self> {
        Self::new_standard(
            user_password,
            &StandardSpec {
                owner: o_string,
                permissions: p_value,
                file_id,
                encrypt_metadata,
                revision: 4,
                key_len: 16,
                cipher: Cipher::Aes,
            },
        )
    }

    /// The file encryption key: ISO 32000-2, Algorithm 2.
    fn derive_file_key(user_password: &str, spec: &StandardSpec<'_>) -> Vec<u8> {
        let pad = padded_password(user_password.as_bytes());

        let mut hasher = md5::Context::new();
        hasher.consume(pad);
        hasher.consume(spec.owner);
        hasher.consume(spec.permissions.to_le_bytes());
        hasher.consume(spec.file_id);

        if spec.revision >= 4 && !spec.encrypt_metadata {
            hasher.consume([0xFF, 0xFF, 0xFF, 0xFF]);
        }

        let mut hash = hasher.finalize().0;
        // Step (h): revision 2 stops here; 3 and later iterate over the first n bytes,
        // which is where `key_len` first matters — hashing all 16 regardless produces
        // the right answer only for a 128-bit key.
        if spec.revision >= 3 {
            for _ in 0..50 {
                let mut h2 = md5::Context::new();
                h2.consume(hash.get(..spec.key_len).unwrap_or(&hash));
                hash = h2.finalize().0;
            }
        }

        hash.get(..spec.key_len).unwrap_or(&hash).to_vec()
    }

    /// Encrypts a new document under AES-256, generating a fresh file key.
    ///
    /// This is the only scheme this engine *writes*. It reads five — RC4 at 40 and 128
    /// bits, AES-128, and AES-256 at revisions 5 and 6 — because files exist that use
    /// them. It writes one, because output is always PDF 2.0, and 7.6.4.1 deprecates
    /// RC4 and the Algorithm 2 key derivation in that very edition. Writing a scheme
    /// the standard tells readers to stop trusting, to a file that declares itself 2.0,
    /// would be putting a weaker guarantee behind a newer number.
    ///
    /// Revision 6, not 5: revision 5 is Adobe's original extension, and its Algorithm
    /// 2.A hashes once where 2.B is deliberately serial. Both are readable here; only
    /// one is worth producing.
    ///
    /// The three algorithms this runs are 8 (`/U`, `/UE`), 9 (`/O`, `/OE`) and 10
    /// (`/Perms`), and the salts are random per document — two files encrypted with the
    /// same password share no `/U`, which is the point of a salt.
    ///
    /// **SASLprep is not applied**, matching [`Self::new_aes256`]: a password this
    /// writes and this reads round-trips, and one outside ASCII may not survive a
    /// conforming reader that does normalise. The gap is the same one, in both
    /// directions.
    ///
    /// # Errors
    /// If the platform's random source or the AES primitives fail, neither of which is
    /// recoverable and neither of which should be papered over with a fixed key.
    pub fn encrypt_new(
        user_password: &str,
        owner_password: &str,
        permissions: i32,
        encrypt_metadata: bool,
    ) -> SyntaxResult<(Self, EncryptionArtifacts)> {
        use rand::RngCore;
        const REVISION: i32 = 6;

        let mut file_key = vec![0u8; 32];
        let mut salts = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut file_key);
        rand::thread_rng().fill_bytes(&mut salts);

        let truncate = |p: &str| p.as_bytes().iter().take(127).copied().collect::<Vec<u8>>();
        let user = truncate(user_password);
        let owner = truncate(owner_password);

        // Algorithm 8: /U is the validation hash followed by both salts, and /UE wraps
        // the file key under a key derived from the second one.
        let (u_validation, u_key) = (&salts[0..8], &salts[8..16]);
        let mut u = hash_2a(REVISION, &user, u_validation, &[]);
        u.extend_from_slice(u_validation);
        u.extend_from_slice(u_key);
        let ue = aes256_cbc_encrypt_no_padding(&hash_2a(REVISION, &user, u_key, &[]), &file_key)
            .ok_or_else(|| SyntaxError::Crypto("could not wrap the file key for /UE".into()))?;

        // Algorithm 9, which differs by hashing the whole 48-byte /U alongside the
        // password. That is what binds the owner entry to this document's user entry.
        let (o_validation, o_key) = (&salts[16..24], &salts[24..32]);
        let mut o = hash_2a(REVISION, &owner, o_validation, &u);
        o.extend_from_slice(o_validation);
        o.extend_from_slice(o_key);
        let oe = aes256_cbc_encrypt_no_padding(&hash_2a(REVISION, &owner, o_key, &u), &file_key)
            .ok_or_else(|| SyntaxError::Crypto("could not wrap the file key for /OE".into()))?;

        let perms = perms_block(&file_key, permissions, encrypt_metadata)?;

        Ok((
            Self {
                encryption_key: file_key,
                revision: REVISION,
                is_aes: true,
                encrypt_metadata,
                access: Access::Owner,
            },
            EncryptionArtifacts { u, ue, o, oe, perms, permissions, encrypt_metadata },
        ))
    }

    /// Opens a public-key encrypted document (7.6.5).
    ///
    /// Unlike every password handler, the file key is not derived *from* a credential —
    /// it is derived from a seed that a credential unwraps. Each `/Recipients` entry is
    /// a CMS `EnvelopedData` holding the same 20-byte seed encrypted to one
    /// certificate, and the key is the digest of that seed followed by **every**
    /// recipient entry, in the order the array gives them. Hashing the entries is what
    /// binds the key to the recipient list: adding a reader changes the key, so a
    /// document cannot be quietly re-addressed.
    ///
    /// Returns `None` when no entry is addressed to this identity, which is the same
    /// answer a wrong password gets.
    ///
    /// `/KDFSalt` is **not** part of this. It appears in the same dictionary and
    /// belongs to PDF 2.0's document MAC, which is a different feature; treating it as
    /// key material would produce a key nothing else computes.
    ///
    /// # Errors
    /// If an entry is addressed to this identity and still fails to open.
    pub fn open_public_key(
        recipients: &[Vec<u8>],
        identity: &crate::cms::RecipientIdentity,
        key_len: usize,
        encrypt_metadata: bool,
    ) -> SyntaxResult<Option<Self>> {
        let mut opened = None;
        for entry in recipients {
            if let Some(envelope) = crate::cms::open_envelope(entry, identity)? {
                opened = Some(envelope);
                break;
            }
        }
        let Some(envelope) = opened else { return Ok(None) };

        Ok(Some(Self::from_public_key_seed(&envelope.seed, recipients, key_len, encrypt_metadata)?))
    }

    /// Encrypts a new document to one or more certificates (7.6.5).
    ///
    /// Takes certificates and no keys: encrypting to someone needs their public half and
    /// nothing of yours. Every recipient gets the same seed sealed to their own
    /// certificate, and therefore the same file key — 7.6.5 varies the *permissions* per
    /// recipient, not the key.
    ///
    /// # Errors
    /// If any certificate carries no usable RSA public key, or an envelope cannot be
    /// sealed. Refuses an empty recipient list: a document nobody can open is not
    /// something to produce quietly.
    pub fn encrypt_to_certificates(
        certificates: &[Vec<u8>],
        permissions: i32,
        encrypt_metadata: bool,
    ) -> SyntaxResult<(Self, Vec<Vec<u8>>)> {
        use rand::RngCore;
        if certificates.is_empty() {
            return Err(SyntaxError::Crypto(
                "a public-key encrypted document needs at least one recipient".into(),
            ));
        }
        let mut seed = [0u8; 20];
        rand::thread_rng().fill_bytes(&mut seed);

        let recipients = certificates
            .iter()
            .map(|certificate| crate::cms::seal_envelope(&seed, permissions, certificate))
            .collect::<SyntaxResult<Vec<_>>>()?;

        let handler = Self::from_public_key_seed(&seed, &recipients, 32, encrypt_metadata)?;
        Ok((handler, recipients))
    }

    /// The derivation 7.6.5.3 defines, shared by both directions.
    ///
    /// One function on purpose. Writing and reading each need this, and two copies of a
    /// key derivation agree with each other for exactly as long as nobody edits one:
    /// the failure mode is a document this engine can open and nothing else can, which
    /// is indistinguishable from success until someone else tries.
    fn from_public_key_seed(
        seed: &[u8],
        recipients: &[Vec<u8>],
        key_len: usize,
        encrypt_metadata: bool,
    ) -> SyntaxResult<Self> {
        // SHA-256 for the 256-bit key of `/CFM /AESV3`, SHA-1 for everything earlier.
        // The digest is truncated to the key length either way.
        let digest = if key_len > 20 {
            let mut hash = Sha256::new();
            public_key_digest_input(&mut hash, seed, recipients, encrypt_metadata);
            hash.finalize().to_vec()
        } else {
            let mut hash = sha1::Sha1::new();
            public_key_digest_input(&mut hash, seed, recipients, encrypt_metadata);
            hash.finalize().to_vec()
        };
        if digest.len() < key_len {
            return Err(SyntaxError::Crypto(
                format!("a {key_len}-byte key cannot come from a {}-byte digest", digest.len())
                    .into(),
            ));
        }

        Ok(Self {
            encryption_key: digest.get(..key_len).unwrap_or(&digest).to_vec(),
            revision: if key_len > 20 { 6 } else { 4 },
            is_aes: true,
            encrypt_metadata,
            // 7.6.5 gives each recipient its own permissions, so there is no owner and
            // user distinction to make: whoever opened it holds what their envelope
            // granted them.
            access: Access::User,
        })
    }
}

/// What 7.6.5.3 hashes: the seed, every recipient entry in order, and — only when the
/// metadata is left as plaintext — four bytes of `0xFF`.
fn public_key_digest_input(
    hash: &mut impl Digest,
    seed: &[u8],
    recipients: &[Vec<u8>],
    encrypt_metadata: bool,
) {
    hash.update(seed);
    for entry in recipients {
        hash.update(entry);
    }
    if !encrypt_metadata {
        hash.update([0xFF; 4]);
    }
}

impl SecurityHandler {
    /// Retrieves the file encryption key from an AES-256 document: Algorithm 2.A.
    ///
    /// Tries the password as the user's, then as the owner's, and returns `None` when
    /// it is neither. Nothing here uses `/ID` — 7.6.4.3.3 deliberately drops it, which
    /// is why an incremental update cannot invalidate the key.
    ///
    /// **SASLprep is not applied.** Step (a) of 2.A calls for RFC 4013 normalisation
    /// before the UTF-8 conversion; this truncates to 127 bytes (step b) and otherwise
    /// takes the string as given. Passwords outside ASCII may therefore fail where a
    /// conforming reader succeeds, and that is a real gap rather than a rounding.
    pub fn new_aes256(password: &str, spec: &AesV5Spec<'_>) -> Option<Self> {
        if spec.u.len() < 48 || spec.o.len() < 48 || spec.ue.len() < 32 || spec.oe.len() < 32 {
            return None;
        }
        let pw = password.as_bytes();
        let pw = pw.get(..127).unwrap_or(pw);
        // Each string's hash, validation salt and key salt; /U is hashed whole with the
        // owner password. The lengths are checked above, so none of these is missing.
        let (Some(u), Some(o)) = (spec.u.get(..48), spec.o.get(..48)) else { return None };
        let (u_hash, u_salts) = u.split_at(32);
        let (o_hash, o_salts) = o.split_at(32);
        let (u_valid, u_key) = u_salts.split_at(8);
        let (o_valid, o_key) = o_salts.split_at(8);

        let (key, access) = if hash_2a(spec.revision, pw, u_valid, &[]) == u_hash {
            // Steps (a), (b), (e): the user password.
            let intermediate = hash_2a(spec.revision, pw, u_key, &[]);
            (aes256_cbc_decrypt_no_padding(&intermediate, spec.ue)?, Access::User)
        } else if hash_2a(spec.revision, pw, o_valid, u) == o_hash {
            // Steps (c), (d): the owner password, which hashes the 48-byte /U with it.
            let intermediate = hash_2a(spec.revision, pw, o_key, u);
            (aes256_cbc_decrypt_no_padding(&intermediate, spec.oe)?, Access::Owner)
        } else {
            return None;
        };

        Some(Self {
            encryption_key: key,
            revision: spec.revision,
            is_aes: true,
            encrypt_metadata: spec.encrypt_metadata,
            access,
        })
    }

    /// Checks `/Perms` against `/P`: Algorithm 2.A step (f).
    ///
    /// A file whose `/Perms` does not decrypt to its own `/P` has had its permissions
    /// edited without the key, which the standard makes detectable precisely so that
    /// stripping them is not silent.
    #[must_use]
    pub fn perms_agree(&self, perms: &[u8], declared: i32) -> bool {
        let Some(plain) = perms.get(..16).and_then(|p| aes256_ecb_decrypt(&self.encryption_key, p))
        else {
            return false;
        };
        if plain.get(9..12) != Some(b"adb".as_slice()) {
            return false;
        }
        plain.first_chunk::<4>().is_some_and(|p| i32::from_le_bytes(*p) == declared)
    }

    /// The file encryption key, for cross-checking key derivation against an
    /// independent implementation of the standard's algorithms.
    #[doc(hidden)]
    #[must_use]
    pub fn file_key(&self) -> &[u8] {
        &self.encryption_key
    }

    /// Whether the password this handler was built from is the document's user
    /// password — Algorithm 6, by way of Algorithm 4 or 5 (7.6.4.4).
    ///
    /// Without this a wrong password derives a wrong key, every string and stream
    /// decrypts to noise, and the document still "opens": `samples/unicode_16.pdf`
    /// reported 1,140 pages and 29,438 font failures rather than refusing.
    ///
    /// Revisions 5 and 6 are not covered here because they validate as part of
    /// deriving the key: [`Self::new_aes256`] returns `None` when the password matches
    /// neither `/U` nor `/O`, so there is no unvalidated handler to check afterwards.
    #[must_use]
    pub fn user_password_matches(&self, u_string: &[u8], file_id: &[u8]) -> bool {
        if self.revision >= 5 || u_string.len() < 16 {
            return true;
        }
        let computed = self.compute_u(file_id);
        if self.revision == 2 {
            // Algorithm 4: /U is the padding string encrypted with the file key.
            return computed == u_string.get(..computed.len()).unwrap_or(u_string);
        }
        // Algorithm 5: only the first 16 bytes are defined; the rest is arbitrary.
        computed.get(..16) == u_string.get(..16)
    }

    /// Whether the password is the document's *owner* password: Algorithm 7 (7.6.4.4).
    ///
    /// `/O` holds the user password encrypted under a key made from the owner
    /// password, so recovering it and checking it as a user password is the test. The
    /// caller passes the recovered password back through [`Self::new_standard`],
    /// because it — not the owner password — is what derives the file key.
    #[must_use]
    pub fn recover_user_password(
        owner_password: &str,
        o_string: &[u8],
        revision: i32,
        key_len: usize,
    ) -> Option<Vec<u8>> {
        if o_string.len() < 32 {
            return None;
        }
        let pad = padded_password(owner_password.as_bytes());

        let mut digest = md5::compute(pad).0;
        if revision >= 3 {
            for _ in 0..50 {
                digest = md5::compute(digest).0;
            }
        }
        let key = digest.get(..key_len.min(16)).unwrap_or(&digest);

        let mut out = o_string.get(..32)?.to_vec();
        if revision == 2 {
            return Some(rc4(key, &out));
        }
        // Algorithm 7 step (b): nineteen down to zero, the reverse of Algorithm 3.
        for round in (0..=19u8).rev() {
            let round_key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
            out = rc4(&round_key, &out);
        }
        Some(out)
    }

    /// `/U` as Algorithm 4 (revision 2) or Algorithm 5 (revision 3 and later) defines.
    fn compute_u(&self, file_id: &[u8]) -> Vec<u8> {
        if self.revision == 2 {
            return rc4(&self.encryption_key, &PAD);
        }
        let mut hasher = md5::Context::new();
        hasher.consume(PAD);
        hasher.consume(file_id);
        let seed = hasher.finalize().0;

        let mut out = rc4(&self.encryption_key, &seed);
        for round in 1..=19u8 {
            let key: Vec<u8> = self.encryption_key.iter().map(|b| b ^ round).collect();
            out = rc4(&key, &out);
        }
        out
    }

    /// Which password authenticated.
    #[must_use]
    pub fn access(&self) -> Access {
        self.access
    }

    /// Records that the owner password authenticated, for the revisions whose password
    /// check is a separate step from deriving the key (7.6.4.4, Algorithms 6 and 7).
    pub fn set_access(&mut self, access: Access) {
        self.access = access;
    }

    /// Whether `/EncryptMetadata` leaves the metadata stream encrypted.
    pub fn should_decrypt_metadata(&self) -> bool {
        self.encrypt_metadata
    }

    /// The per-object key: ISO 32000-2, Algorithm 1.
    fn derive_object_key(&self, obj_id: u32, gen_num: u16) -> Vec<u8> {
        if self.revision >= 5 {
            // ISO 32000-2 Clause 7.6.4.3.4: "For Revision 5 and later, the encryption key
            // shall be used directly to decrypt the stream or string data... without further derivation."
            return self.encryption_key.clone();
        }

        let mut key = self.encryption_key.clone();
        key.extend_from_slice(&obj_id.to_le_bytes()[..3]);
        key.extend_from_slice(&gen_num.to_le_bytes()[..2]);

        // Step (b): AES adds the four bytes 73 41 6C 54, whatever the revision.
        if self.is_aes {
            key.extend_from_slice(b"sAlT");
        }

        let hash = md5::compute(&key);
        // Step (d): the object key is n + 5 bytes, to a maximum of 16. Returning all
        // 16 regardless is correct only for a 128-bit file key, and silently wrong for
        // the 40-bit default of `/V 1`.
        let n = (self.encryption_key.len() + 5).min(16);
        hash.0.get(..n).unwrap_or(&hash.0).to_vec()
    }

    /// Encrypts stream data for the given indirect object.
    pub fn encrypt_stream(&self, data: &[u8], obj_id: u32, gen_num: u16) -> SyntaxResult<Vec<u8>> {
        let key = self.derive_object_key(obj_id, gen_num);
        self.encrypt_with_key(data, &key)
    }

    // Three further `decrypt_bytes_*` variants stood here — one without the per-object
    // salt, one with, one recomputing the key as though `/EncryptMetadata` were false.
    // None had a caller. Alternative key derivations sitting in a crypto module are a
    // hazard rather than an option: `decrypt_bytes` below is Algorithm 1, and there is
    // no second answer to pick from.

    /// Decrypts data for the given indirect object.
    pub fn decrypt_bytes(
        &self,
        data: &[u8],
        object_id: u32,
        generation: u16,
    ) -> SyntaxResult<Vec<u8>> {
        let key = self.derive_object_key(object_id, generation);
        self.decrypt_with_key(data, &key)
    }

    fn decrypt_block_aes(
        &self,
        cipher128: Option<&Aes128>,
        cipher256: Option<&Aes256>,
        block_ref: &mut Block,
    ) {
        if let Some(c) = cipher128 {
            c.decrypt_block(block_ref);
        } else if let Some(c) = cipher256 {
            c.decrypt_block(block_ref);
        }
    }

    fn remove_pkcs7_padding(&self, result: &mut Vec<u8>) {
        if let Some(&last_byte) = result.last() {
            let pad_len = last_byte as usize;
            if pad_len > 0
                && pad_len <= 16
                && result.len() >= pad_len
                && result
                    .get(result.len() - pad_len..)
                    .is_some_and(|tail| tail.iter().all(|&b| b == last_byte))
            {
                result.truncate(result.len() - pad_len);
            }
        }
    }

    #[allow(clippy::manual_is_multiple_of)]
    fn decrypt_with_key(&self, data: &[u8], key: &[u8]) -> SyntaxResult<Vec<u8>> {
        // RC4 is a stream cipher: no IV, no block alignment, no padding, and the
        // ciphertext is the same length as the plaintext. Falling through to the AES
        // path below would have read its first sixteen bytes as an IV.
        if !self.is_aes {
            return Ok(rc4(key, data));
        }
        let Some((iv, ciphertext)) = data.split_first_chunk::<16>() else {
            return Ok(data.to_vec());
        };
        if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
            return Ok(data.to_vec());
        }

        let mut result = Vec::with_capacity(ciphertext.len());
        let mut prev_block = *iv;

        let (cipher128, cipher256) = Self::aes_ciphers(key)?;

        for chunk in ciphertext.chunks(16) {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            let block_ref = Block::from_mut_slice(&mut block);
            self.decrypt_block_aes(cipher128.as_ref(), cipher256.as_ref(), block_ref);
            xor_into(&mut block, &prev_block);
            result.extend_from_slice(&block);
            prev_block.copy_from_slice(chunk);
        }

        self.remove_pkcs7_padding(&mut result);
        Ok(result)
    }

    /// The AES cipher for a key of the one length that names it. Shared by both
    /// directions, which had the same twenty lines each.
    fn aes_ciphers(key: &[u8]) -> SyntaxResult<(Option<Aes128>, Option<Aes256>)> {
        match key.len() {
            16 => Ok((
                Some(
                    Aes128::new_from_slice(key)
                        .map_err(|_| SyntaxError::Crypto("AES-128 init fail".into()))?,
                ),
                None,
            )),
            32 => Ok((
                None,
                Some(
                    Aes256::new_from_slice(key)
                        .map_err(|_| SyntaxError::Crypto("AES-256 init fail".into()))?,
                ),
            )),
            other => Err(SyntaxError::Crypto(format!("Invalid AES key length: {other}").into())),
        }
    }

    fn encrypt_with_key(&self, data: &[u8], key: &[u8]) -> SyntaxResult<Vec<u8>> {
        if !self.is_aes {
            return Ok(rc4(key, data));
        }
        use rand::RngCore;
        let mut iv = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut iv);

        let mut result = Vec::with_capacity(iv.len() + data.len() + 16);
        result.extend_from_slice(&iv);

        // PKCS#7 Padding
        let pad_len = 16 - (data.len() % 16);
        let mut padded_data = data.to_vec();
        #[allow(clippy::cast_possible_truncation)]
        padded_data.extend(vec![pad_len as u8; pad_len]);

        let (cipher128, cipher256) = Self::aes_ciphers(key)?;

        let mut prev_block = [0u8; 16];
        prev_block.copy_from_slice(&iv);

        for chunk in padded_data.chunks(16) {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            xor_into(&mut block, &prev_block);
            let block_ref = Block::from_mut_slice(&mut block);
            if let Some(c) = &cipher128 {
                c.encrypt_block(block_ref);
            } else if let Some(c) = &cipher256 {
                c.encrypt_block(block_ref);
            }
            result.extend_from_slice(&block);
            prev_block.copy_from_slice(&block);
        }

        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `/Encrypt` values of `samples/unicode_16.pdf`, which is V4/R4 with `/CFM
    /// /AESV2`, `/Length 128` and an empty user password. Written out rather than read
    /// from the file so the test stays self-contained, as every other test here does.
    const O: &str = "fd2c3d3ce19144d01850580c7870bd45fba3474163aac53f0647ad421d4d7030";
    const U: &str = "18ff103cead285b9cf3b3b9694b40cc328bf4e5e4e758a4164004e56fffa0108";
    const ID: &str = "3232363431643233306330623665393339323565656363616430313364346533";
    /// `/P 4294966260`, which is these 32 bits read as signed.
    const P: i32 = -1036;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn hexs(bytes: &[u8]) -> String {
        use std::fmt::Write;
        bytes.iter().fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
    }

    fn handler_for(password: &str) -> SecurityHandler {
        SecurityHandler::new_v4(password, &hex(O), &hex(U), P, &hex(ID), true).expect("builds")
    }

    #[test]
    fn algorithm_2_matches_an_independent_derivation() {
        // Computed separately with CommonCrypto against ISO 32000-2 Algorithm 2, which
        // is how the /P defect was isolated: the key was right whenever /P was, and the
        // caller was passing 0.
        assert_eq!(hexs(handler_for("").file_key()), "d889527373ba8d339c29e3d0d0f7a3c9");
    }

    #[test]
    fn the_right_password_validates_and_a_wrong_one_does_not() {
        // Algorithm 6. Without it a wrong password derives a wrong key, every object
        // decrypts to noise, and the document still reports 1,140 pages.
        assert!(handler_for("").user_password_matches(&hex(U), &hex(ID)));
        assert!(!handler_for("wrong").user_password_matches(&hex(U), &hex(ID)));
        assert!(!handler_for("also wrong").user_password_matches(&hex(U), &hex(ID)));
    }

    #[test]
    fn a_wrong_permissions_value_changes_the_key() {
        // The defect itself, as a unit: /P is hashed into the key, so reading
        // 4294966260 as "unrepresentable, use 0" silently produced a different key.
        let right = handler_for("").file_key().to_vec();
        let wrong = SecurityHandler::new_v4("", &hex(O), &hex(U), 0, &hex(ID), true)
            .expect("builds")
            .file_key()
            .to_vec();
        assert_ne!(right, wrong);
    }

    /// Reference values for RC4 revisions, computed by `scripts/test/make_encrypted.py`,
    /// which implements Algorithms 1 to 5 from the standard with only hashlib. Whatever
    /// these assert, they assert independently of the code under test.
    mod rc4_revisions {
        use super::*;

        const FILE_ID: &str = "00112233445566778899aabbccddeeff";
        const P: i32 = -4;

        fn rc4_handler(owner: &[u8], revision: i32, key_len: usize) -> SecurityHandler {
            SecurityHandler::new_standard(
                "",
                &StandardSpec {
                    owner,
                    permissions: P,
                    file_id: &hex(FILE_ID),
                    encrypt_metadata: true,
                    revision,
                    key_len,
                    cipher: Cipher::Rc4,
                },
            )
            .expect("builds")
        }

        #[test]
        fn revision_2_derives_a_forty_bit_key() {
            let o = hex("2055c756c72e1ad702608e8196acad447ad32d17cff583235f6dd15fed7dab67");
            let u = hex("e6f8e044f4f9dc0158c31560c11e2dbda4fe3487341bc7a11c77e297701a83cc");
            let h = rc4_handler(&o, 2, 5);
            assert_eq!(hexs(h.file_key()), "85fe7c5d51", "Algorithm 2, no iteration at R2");
            assert!(h.user_password_matches(&u, &hex(FILE_ID)), "Algorithm 4");
            assert!(!h.file_key().is_empty());
        }

        #[test]
        fn revision_3_derives_a_hundred_and_twenty_eight_bit_key() {
            let o = hex("36451bd39d753b7c1d10922c28e6665aa4f3353fb0348b536893e3b1db5c579b");
            let u = hex("1e901c0cd9f1675370edfbad8a6fe84028bf4e5e4e758a4164004e56fffa0108");
            let h = rc4_handler(&o, 3, 16);
            assert_eq!(hexs(h.file_key()), "6e6c4cba9f2e6bcb27e743d91e5fabc5");
            assert!(h.user_password_matches(&u, &hex(FILE_ID)), "Algorithm 5");
            assert!(!h.user_password_matches(&hex(&"aa".repeat(32)), &hex(FILE_ID)));
        }

        #[test]
        fn an_rc4_stream_round_trips_at_its_own_length() {
            // RC4 adds no IV and no padding, which is why `decrypt_with_key` must not
            // reach the AES path: that reads the first sixteen bytes as an IV.
            let o = hex("36451bd39d753b7c1d10922c28e6665aa4f3353fb0348b536893e3b1db5c579b");
            let h = rc4_handler(&o, 3, 16);
            let plain = b"BT /F1 12 Tf (hello) Tj ET";
            let cipher = h.encrypt_stream(plain, 7, 0).expect("encrypts");
            assert_eq!(cipher.len(), plain.len(), "a stream cipher changes no lengths");
            assert_eq!(h.decrypt_bytes(&cipher, 7, 0).expect("decrypts"), plain);
        }

        #[test]
        fn the_object_key_is_n_plus_five_bytes() {
            // Algorithm 1 step (d). Returning all sixteen is right only for a 128-bit
            // file key, and was what the code did for every key length.
            let o = hex("2055c756c72e1ad702608e8196acad447ad32d17cff583235f6dd15fed7dab67");
            let h = rc4_handler(&o, 2, 5);
            assert_eq!(hexs(&h.derive_object_key(7, 0)), "aff63a256e8c21ed8b5c");
            assert_eq!(h.derive_object_key(7, 0).len(), 10, "5 + 5");
        }
    }

    /// Algorithms 2.A and 2.B against `scripts/test/make_encrypted.py`, which
    /// transcribes them from ISO 32000-2 with only `hashlib` and a pure-Python AES.
    /// The AES there is itself checked against FIPS-197, so a disagreement below means
    /// one of the two transcriptions is wrong rather than both being wrong together.
    mod aes256 {
        use super::*;

        const SALT: &str = "0011223344556677";

        #[test]
        fn algorithm_2b_matches_an_independent_transcription() {
            assert_eq!(
                hexs(&hash_2b(b"", b"", sha256_of(b"", &hex(SALT), b""))),
                "c2e2dc9383748384b0ef05fdbc769d3879a739cffd5a05a7d6bb2958d0f9ccf0"
            );
            assert_eq!(
                hexs(&hash_2a(6, b"password", &hex(SALT), b"")),
                "03ccc9a6b2caf2fa710326f2b867dfe523a6006e711411738233fa1831db58fb"
            );
        }

        #[test]
        fn the_owner_path_folds_the_forty_eight_byte_u_into_the_hash() {
            // 2.A step (c). Omitting /U makes every owner password fail, and nothing
            // else would notice, because the user path is tried first.
            let udata: Vec<u8> = (0..48u8).collect();
            assert_eq!(
                hexs(&hash_2a(6, b"", &hex(SALT), &udata)),
                "c7f2cf304927163bf52398502c32b09dd366a5b0192f927a01a7ba3a98dc9fda"
            );
        }

        #[test]
        fn revision_5_hashes_once_where_revision_6_iterates() {
            // Adobe's extension, which PDF 2.0 deprecates but files still use.
            assert_eq!(
                hexs(&hash_2a(5, b"", &hex(SALT), b"")),
                "d1a5f998fa6ed82da6943127533b412f2286b30c8473a819f70a8fec5913fea7"
            );
            assert_ne!(hash_2a(5, b"", &hex(SALT), b""), hash_2a(6, b"", &hex(SALT), b""));
        }

        #[test]
        fn a_short_or_absent_string_refuses_rather_than_guessing() {
            let spec = AesV5Spec {
                u: &[0u8; 8],
                ue: &[0u8; 32],
                o: &[0u8; 48],
                oe: &[0u8; 32],
                revision: 6,
                encrypt_metadata: true,
            };
            assert!(SecurityHandler::new_aes256("", &spec).is_none(), "/U is 48 bytes");
        }

        fn sha256_of(password: &[u8], salt: &[u8], udata: &[u8]) -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(password);
            h.update(salt);
            h.update(udata);
            h.finalize().into()
        }
    }

    /// The `/Encrypt` `encrypt_new` writes, read back the way a file's would be.
    fn reopen(artifacts: &EncryptionArtifacts, password: &str) -> Option<SecurityHandler> {
        SecurityHandler::new_aes256(
            password,
            &AesV5Spec {
                u: &artifacts.u,
                ue: &artifacts.ue,
                o: &artifacts.o,
                oe: &artifacts.oe,
                revision: 6,
                encrypt_metadata: artifacts.encrypt_metadata,
            },
        )
    }

    /// What is written has to be readable by the path that reads real files. That path
    /// is the one verified against PDFKit on fourteen documents, so agreeing with it is
    /// a stronger statement than agreeing with a second copy of the writing code.
    #[test]
    fn what_is_encrypted_can_be_opened_by_either_password() {
        let (handler, artifacts) =
            SecurityHandler::encrypt_new("open me", "own me", -3904, true).expect("a handler");

        let as_user = reopen(&artifacts, "open me").expect("the user password should open it");
        assert_eq!(as_user.file_key(), handler.file_key());
        assert_eq!(as_user.access(), Access::User);

        let as_owner = reopen(&artifacts, "own me").expect("the owner password should open it");
        assert_eq!(as_owner.file_key(), handler.file_key(), "the two passwords hide one key");
        assert_eq!(as_owner.access(), Access::Owner);
    }

    #[test]
    fn a_wrong_password_does_not_open_it() {
        let (_, artifacts) =
            SecurityHandler::encrypt_new("open me", "own me", -1, true).expect("a handler");
        assert!(reopen(&artifacts, "open mf").is_none());
        assert!(reopen(&artifacts, "").is_none());
        assert!(reopen(&artifacts, "own m").is_none());
    }

    /// Algorithm 10 exists so that editing `/P` without the key is detectable. If the
    /// block this writes did not decrypt back to the `/P` beside it, every reader that
    /// checks step (f) would report the file as tampered with.
    #[test]
    fn perms_decrypts_to_the_permissions_written_beside_it() {
        for declared in [-1, -3904, -44, i32::MIN] {
            let (handler, artifacts) =
                SecurityHandler::encrypt_new("pw", "opw", declared, true).expect("a handler");
            assert!(
                handler.perms_agree(&artifacts.perms, declared),
                "/Perms does not agree with /P {declared}"
            );
            assert!(!handler.perms_agree(&artifacts.perms, declared ^ 0x4), "any /P agreed");
        }
    }

    /// Salts are per document. Two files encrypted with one password sharing a `/U`
    /// would tell an observer they share a password, and would make one precomputation
    /// serve both.
    #[test]
    fn two_documents_with_one_password_share_nothing() {
        let (first_key, first) =
            SecurityHandler::encrypt_new("same", "same", -1, true).expect("a handler");
        let (second_key, second) =
            SecurityHandler::encrypt_new("same", "same", -1, true).expect("a handler");
        assert_ne!(first.u, second.u, "the /U entries are identical");
        assert_ne!(first.ue, second.ue);
        assert_ne!(first.o, second.o);
        assert_ne!(first_key.file_key(), second_key.file_key(), "the file key was reused");
    }

    /// And the key it hands back actually encrypts: what one handler writes, a handler
    /// rebuilt from the `/Encrypt` reads.
    #[test]
    fn data_encrypted_with_the_new_key_decrypts_after_reopening() {
        let (handler, artifacts) =
            SecurityHandler::encrypt_new("pw", "opw", -1, true).expect("a handler");
        let plain = b"Hello, /Contents. This is longer than one AES block.";
        let ciphertext = handler.encrypt_stream(plain, 7, 0).expect("ciphertext");
        assert_ne!(&ciphertext[..], &plain[..], "the data was not encrypted");

        let reopened = reopen(&artifacts, "pw").expect("a handler");
        assert_eq!(reopened.decrypt_bytes(&ciphertext, 7, 0).expect("plaintext"), plain);
    }

    /// A throwaway RSA identity that may be a recipient. Made here rather than checked
    /// in, for the reason `cms.rs` gives: a private key in the tree is a private key in
    /// the tree.
    fn recipient(serial: u32) -> (Vec<u8>, crate::cms::RecipientIdentity) {
        use der::Encode;
        use rsa::pkcs8::EncodePrivateKey;
        use std::str::FromStr;
        use x509_cert::builder::{Builder, CertificateBuilder, Profile};

        let key = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("a key");
        let signing = rsa::pkcs1v15::SigningKey::<Sha256>::new(key.clone());
        let builder = CertificateBuilder::new(
            Profile::Root,
            // Distinct per certificate, as a real issuer's are. Two certificates
            // sharing an issuer and a serial make `RecipientIdentifier` ambiguous, and
            // the first version of these tests built exactly that and read the
            // resulting false match as an engine defect.
            x509_cert::serial_number::SerialNumber::from(serial),
            x509_cert::time::Validity::from_now(std::time::Duration::from_hours(1))
                .expect("a validity"),
            x509_cert::name::Name::from_str(&format!("CN=fepdf recipient {serial}"))
                .expect("a name"),
            x509_cert::spki::SubjectPublicKeyInfoOwned::from_key(key.to_public_key())
                .expect("a key"),
            &signing,
        )
        .expect("a builder");
        let certificate: x509_cert::Certificate =
            builder.build::<rsa::pkcs1v15::Signature>().expect("a certificate");
        let der = certificate.to_der().expect("DER");
        let identity = crate::cms::RecipientIdentity::from_der(
            &der,
            key.to_pkcs8_der().expect("PKCS#8").as_bytes(),
        )
        .expect("an identity");
        (der, identity)
    }

    /// What is sealed can be opened, and by the certificate it was sealed to.
    #[test]
    fn a_document_encrypted_to_a_certificate_opens_with_its_key() {
        let (certificate, identity) = recipient(1);
        let (handler, recipients) =
            SecurityHandler::encrypt_to_certificates(&[certificate], -1, true).expect("sealed");

        let opened = SecurityHandler::open_public_key(&recipients, &identity, 32, true)
            .expect("no failure")
            .expect("the recipient should be able to open it");
        assert_eq!(opened.file_key(), handler.file_key(), "the two derived different keys");
    }

    #[test]
    fn a_certificate_it_was_not_addressed_to_does_not_open_it() {
        let (certificate, _) = recipient(1);
        let (_, stranger) = recipient(2);
        let (_, recipients) =
            SecurityHandler::encrypt_to_certificates(&[certificate], -1, true).expect("sealed");
        assert!(
            SecurityHandler::open_public_key(&recipients, &stranger, 32, true)
                .expect("no failure")
                .is_none(),
            "a stranger opened it"
        );
    }

    /// Several recipients, one key. 7.6.5 varies the permissions per recipient and not
    /// the key, so each of them has to arrive at the same one.
    #[test]
    fn every_recipient_derives_the_same_key() {
        let (first_der, first) = recipient(1);
        let (second_der, second) = recipient(2);
        let (handler, recipients) =
            SecurityHandler::encrypt_to_certificates(&[first_der, second_der], -1, true)
                .expect("sealed");
        assert_eq!(recipients.len(), 2, "one envelope per recipient");

        for identity in [&first, &second] {
            let opened = SecurityHandler::open_public_key(&recipients, identity, 32, true)
                .expect("no failure")
                .expect("this recipient should open it");
            assert_eq!(opened.file_key(), handler.file_key());
        }
    }

    /// The derivation hashes every entry, so the recipient list is part of the key. A
    /// document cannot be re-addressed by appending an envelope to `/Recipients`.
    #[test]
    fn adding_a_recipient_afterwards_changes_the_key() {
        let (certificate, identity) = recipient(1);
        let (_, mut recipients) =
            SecurityHandler::encrypt_to_certificates(&[certificate], -1, true).expect("sealed");
        let honest = SecurityHandler::open_public_key(&recipients, &identity, 32, true)
            .expect("no failure")
            .expect("opens");

        recipients.push(recipients[0].clone());
        let tampered = SecurityHandler::open_public_key(&recipients, &identity, 32, true)
            .expect("no failure")
            .expect("still opens, with a different key");
        assert_ne!(
            honest.file_key(),
            tampered.file_key(),
            "the recipient list is not bound into the key"
        );
    }

    #[test]
    fn encrypting_to_nobody_is_refused() {
        assert!(SecurityHandler::encrypt_to_certificates(&[], -1, true).is_err());
    }

    #[test]
    fn rc4_round_trips_and_matches_a_published_vector() {
        // RFC 6229's first vector for the 40-bit key 0x0102030405.
        let key = [0x01, 0x02, 0x03, 0x04, 0x05];
        let stream = rc4(&key, &[0u8; 16]);
        assert_eq!(stream[0], 0xb2);
        assert_eq!(stream[1], 0x39);
        assert_eq!(stream[2], 0x63);
        assert_eq!(stream[3], 0x05);
        assert_eq!(rc4(&key, &stream), vec![0u8; 16], "RC4 is its own inverse");
    }
}
