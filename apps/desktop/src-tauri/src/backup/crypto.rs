//! Authenticated encryption for KnowStar `.ksbackup` workspace snapshots.
//!
//! Binary container layout (all header bytes are bound as AES-256-GCM AAD):
//! - `[0..4]`   magic: `b"KSBK"`
//! - `[4..6]`   format version: `u16` big-endian (1 = single message, 2 = STREAM)
//! - `[6..8]`   flags: `u16` big-endian (`0`)
//! - `[8..12]`  PBKDF2-HMAC-SHA256 iterations: `u32` big-endian (`600_000` in production)
//! - `[12..28]` salt: 16 random bytes (OS CSPRNG via `getrandom`)
//! - `[28..40]` v1 nonce or v2 STREAM nonce prefix plus reserved bytes
//! - `[40..]`   one v1 ciphertext + tag, or v2 records (see `stream`)

mod stream;
pub(super) use stream::{decrypt_file, encrypt_stream};

use aes_gcm::aead::{Aead, AeadInPlace, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;

use crate::error::{AppError, AppResult};

pub const MAGIC: &[u8; 4] = b"KSBK";
pub const FORMAT_VERSION: u16 = 1;
const STREAM_VERSION: u16 = 2;
pub const FLAGS_DEFAULT: u16 = 0;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
pub const HEADER_LEN: usize = 4 + 2 + 2 + 4 + SALT_LEN + NONCE_LEN;
pub const TAG_LEN: usize = 16;
pub const MIN_ENCRYPTED_LEN: usize = HEADER_LEN + TAG_LEN;

/// OWASP-recommended PBKDF2-HMAC-SHA256 iteration count used for production backups.
pub const PRODUCTION_PBKDF2_ITERATIONS: u32 = 600_000;
/// Minimum accepted iteration count when decrypting in production builds (downgrade defense).
pub const MIN_PRODUCTION_ITERATIONS: u32 = 100_000;
/// Upper bound to prevent CPU exhaustion from malformed headers.
pub const MAX_ALLOWED_ITERATIONS: u32 = 5_000_000;

#[cfg(test)]
pub(crate) const TEST_DEFAULT_PBKDF2_ITERATIONS: u32 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupHeader {
    pub version: u16,
    pub flags: u16,
    pub iterations: u32,
    pub salt: [u8; SALT_LEN],
    pub nonce: [u8; NONCE_LEN],
}

impl BackupHeader {
    fn fresh(version: u16, iterations: u32) -> AppResult<Self> {
        validate_iterations(iterations, cfg!(not(test)))?;
        let mut salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut salt)
            .map_err(|e| AppError::unknown(format!("OS CSPRNG failed generating salt: {e}")))?;
        let prefix_len = if version == STREAM_VERSION {
            stream::PREFIX_LEN
        } else {
            NONCE_LEN
        };
        getrandom::getrandom(&mut nonce[..prefix_len])
            .map_err(|e| AppError::unknown(format!("OS CSPRNG failed generating nonce: {e}")))?;
        Ok(Self {
            version,
            flags: FLAGS_DEFAULT,
            iterations,
            salt,
            nonce,
        })
    }

    fn cipher(&self, password: &str) -> Aes256Gcm {
        let mut key = derive_key(password, &self.salt, self.iterations);
        let cipher = Aes256Gcm::new((&key).into());
        wipe_key(&mut key);
        cipher
    }

    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut header = [0u8; HEADER_LEN];
        header[0..4].copy_from_slice(MAGIC);
        header[4..6].copy_from_slice(&self.version.to_be_bytes());
        header[6..8].copy_from_slice(&self.flags.to_be_bytes());
        header[8..12].copy_from_slice(&self.iterations.to_be_bytes());
        header[12..28].copy_from_slice(&self.salt);
        header[28..40].copy_from_slice(&self.nonce);
        header
    }
}

pub fn backup_auth_failed(message: impl Into<String>) -> AppError {
    AppError::new("backup_auth_failed", message)
}

pub fn validate_passphrase(password: &str) -> AppResult<()> {
    if password.is_empty() {
        return Err(AppError::invalid_input("Backup passphrase cannot be empty"));
    }
    Ok(())
}

fn active_encryption_iterations() -> u32 {
    #[cfg(test)]
    {
        TEST_DEFAULT_PBKDF2_ITERATIONS
    }
    #[cfg(not(test))]
    {
        PRODUCTION_PBKDF2_ITERATIONS
    }
}

fn validate_iterations(iterations: u32, enforce_production_floor: bool) -> AppResult<()> {
    let min_iters = if enforce_production_floor {
        MIN_PRODUCTION_ITERATIONS
    } else {
        1
    };
    if iterations < min_iters || iterations > MAX_ALLOWED_ITERATIONS {
        return Err(backup_auth_failed(format!(
            "Unsupported PBKDF2 iteration count in .ksbackup header: {iterations}"
        )));
    }
    Ok(())
}

fn parse_header_with_policy(
    data: &[u8],
    enforce_production_floor: bool,
) -> AppResult<BackupHeader> {
    if data.len() < MIN_ENCRYPTED_LEN {
        return Err(backup_auth_failed(
            "Backup file is truncated or too small to be a valid .ksbackup archive",
        ));
    }

    if &data[0..4] != MAGIC {
        return Err(backup_auth_failed(
            "Invalid .ksbackup file header (missing KSBK magic)",
        ));
    }

    let version = u16::from_be_bytes([data[4], data[5]]);
    if !matches!(version, FORMAT_VERSION | STREAM_VERSION) {
        return Err(backup_auth_failed(format!(
            "Unsupported .ksbackup format version: {version}"
        )));
    }

    let flags = u16::from_be_bytes([data[6], data[7]]);
    if flags != FLAGS_DEFAULT {
        return Err(backup_auth_failed(format!(
            "Unsupported .ksbackup header flags: {flags:#06x}"
        )));
    }

    let iterations = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    validate_iterations(iterations, enforce_production_floor)?;

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&data[12..28]);

    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&data[28..40]);
    if version == STREAM_VERSION && nonce[stream::PREFIX_LEN..].iter().any(|&b| b != 0) {
        return Err(backup_auth_failed("Invalid .ksbackup STREAM header"));
    }

    Ok(BackupHeader {
        version,
        flags,
        iterations,
        salt,
        nonce,
    })
}

pub fn parse_header(data: &[u8]) -> AppResult<BackupHeader> {
    parse_header_with_policy(data, cfg!(not(test)))
}

fn derive_key(password: &str, salt: &[u8; SALT_LEN], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut key);
    key
}

fn wipe_key(key: &mut [u8; 32]) {
    key.fill(0);
    std::hint::black_box(key);
}

fn encrypt_bytes_internal(
    plaintext: &[u8],
    password: &str,
    iterations: u32,
) -> AppResult<Vec<u8>> {
    validate_passphrase(password)?;
    let fields = BackupHeader::fresh(FORMAT_VERSION, iterations)?;
    let header = fields.encode();
    let cipher = fields.cipher(password);

    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&fields.nonce),
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|e| AppError::unknown(format!("AES-256-GCM encryption failed: {e}")))?;

    let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Encrypts `plaintext` into the authenticated `.ksbackup` binary container using
/// PBKDF2-HMAC-SHA256 (`600_000` iterations in production) + AES-256-GCM with full header AAD.
pub fn encrypt_bytes(plaintext: &[u8], password: &str) -> AppResult<Vec<u8>> {
    encrypt_bytes_internal(plaintext, password, active_encryption_iterations())
}

#[cfg(test)]
pub(crate) fn encrypt_bytes_with_iterations(
    plaintext: &[u8],
    password: &str,
    iterations: u32,
) -> AppResult<Vec<u8>> {
    encrypt_bytes_internal(plaintext, password, iterations)
}

/// Decrypts and authenticates a `.ksbackup` binary container.
/// Rejects invalid magic, truncated payloads, tampered header/AAD/ciphertext/tag,
/// and wrong passphrases with `code == "backup_auth_failed"`.
pub fn decrypt_bytes(data: &[u8], password: &str) -> AppResult<(BackupHeader, Vec<u8>)> {
    decrypt_bytes_with_policy(data, password, cfg!(not(test)))
}

fn decrypt_bytes_with_policy(
    data: &[u8],
    password: &str,
    enforce_production_floor: bool,
) -> AppResult<(BackupHeader, Vec<u8>)> {
    validate_passphrase(password)?;
    let header = parse_header_with_policy(data, enforce_production_floor)?;

    let payload = &data[HEADER_LEN..];
    let plaintext = if header.version == FORMAT_VERSION {
        decrypt_v1(&header, payload.to_vec(), password)?
    } else {
        let mut out = Vec::new();
        stream::decrypt_records(&header, payload, &mut out, password)?;
        out
    };

    Ok((header, plaintext))
}

fn decrypt_v1(header: &BackupHeader, mut payload: Vec<u8>, password: &str) -> AppResult<Vec<u8>> {
    header
        .cipher(password)
        .decrypt_in_place(
            Nonce::from_slice(&header.nonce),
            &header.encode(),
            &mut payload,
        )
        .map_err(|_| auth_error())?;
    Ok(payload)
}

fn auth_error() -> AppError {
    backup_auth_failed(
        "Decryption failed: wrong passphrase or corrupted/tampered .ksbackup archive",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_256_gcm_roundtrip_and_unique_salt_nonce() {
        let payload = b"KnowStar encrypted workspace payload with UTF-8 \xe4\xb8\xad\xe6\x96\x87";
        let ct1 = encrypt_bytes(payload, "correct-horse-battery-staple").unwrap();
        let ct2 = encrypt_bytes(payload, "correct-horse-battery-staple").unwrap();

        assert_eq!(&ct1[0..4], b"KSBK");
        assert_ne!(ct1, ct2, "fresh random salt and nonce must produce distinct ciphertexts");

        let (hdr1, pt1) = decrypt_bytes(&ct1, "correct-horse-battery-staple").unwrap();
        let (hdr2, pt2) = decrypt_bytes(&ct2, "correct-horse-battery-staple").unwrap();
        assert_eq!(hdr1.version, FORMAT_VERSION);
        assert_eq!(hdr1.flags, FLAGS_DEFAULT);
        assert_ne!(hdr1.salt, hdr2.salt);
        assert_ne!(hdr1.nonce, hdr2.nonce);
        assert_eq!(pt1, payload);
        assert_eq!(pt2, payload);
    }

    #[test]
    fn empty_plaintext_roundtrip_and_empty_passphrase_rejected() {
        let ct = encrypt_bytes(b"", "my-pass").unwrap();
        assert_eq!(ct.len(), MIN_ENCRYPTED_LEN);
        let (_, pt) = decrypt_bytes(&ct, "my-pass").unwrap();
        assert!(pt.is_empty());

        let err = encrypt_bytes(b"hello", "").unwrap_err();
        assert_eq!(err.code, "invalid_input");

        let err_dec = decrypt_bytes(&ct, "").unwrap_err();
        assert_eq!(err_dec.code, "invalid_input");
    }

    #[test]
    fn wrong_passphrase_rejected_with_backup_auth_failed() {
        let ct = encrypt_bytes(b"secret workspace data", "right-pass").unwrap();
        let err = decrypt_bytes(&ct, "wrong-pass").unwrap_err();
        assert_eq!(err.code, "backup_auth_failed");
    }

    #[test]
    fn tampered_header_aad_ciphertext_tag_and_truncation_all_fail_with_backup_auth_failed() {
        let ct = encrypt_bytes(b"integrity protected bytes 1234567890", "strong-pass").unwrap();

        // Flip every critical region: magic, version, flags, iterations, salt, nonce, ciphertext, tag
        for idx in [0usize, 4, 6, 11, 15, 30, HEADER_LEN, ct.len() - 1] {
            let mut mutated = ct.clone();
            mutated[idx] ^= 0x01;
            let err = decrypt_bytes(&mutated, "strong-pass").unwrap_err();
            assert_eq!(
                err.code, "backup_auth_failed",
                "flipping byte {idx} must fail with backup_auth_failed"
            );
        }

        // Appended trailing byte must also fail authentication
        let mut extended = ct.clone();
        extended.push(0x00);
        let err_ext = decrypt_bytes(&extended, "strong-pass").unwrap_err();
        assert_eq!(err_ext.code, "backup_auth_failed");

        // Truncated files must fail with backup_auth_failed
        for trunc_len in [0usize, 3, 4, 39, 40, MIN_ENCRYPTED_LEN - 1, ct.len() - 1] {
            let err = decrypt_bytes(&ct[..trunc_len], "strong-pass").unwrap_err();
            assert_eq!(
                err.code, "backup_auth_failed",
                "truncated length {trunc_len} must fail with backup_auth_failed"
            );
        }
    }

    #[test]
    fn production_policy_rejects_downgraded_iterations_and_accepts_600k() {
        assert_eq!(PRODUCTION_PBKDF2_ITERATIONS, 600_000);
        let weak = encrypt_bytes_with_iterations(b"abc", "pw", 500).unwrap();
        let err = decrypt_bytes_with_policy(&weak, "pw", true).unwrap_err();
        assert_eq!(err.code, "backup_auth_failed");

        // Verify exact production floor (100_000) roundtrips under production policy
        let strong = encrypt_bytes_with_iterations(b"prod-ok", "pw", MIN_PRODUCTION_ITERATIONS)
            .unwrap();
        let (hdr, pt) = decrypt_bytes_with_policy(&strong, "pw", true).unwrap();
        assert_eq!(hdr.iterations, MIN_PRODUCTION_ITERATIONS);
        assert_eq!(pt, b"prod-ok");
    }
}
