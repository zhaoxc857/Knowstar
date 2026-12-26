//! KSBK v2 uses RustCrypto STREAM BE32 over AES-256-GCM. The 7-byte
//! nonce prefix is followed by five reserved zero bytes in the file header.
//! STREAM supplies the counter and last-block flag. Every record has the
//! entire header as AAD and a 16-byte tag. Full records contain 1 MiB of
//! plaintext. A mandatory short record terminates the stream, with just
//! the tag when the plaintext length is an exact multiple of 1 MiB.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, Write};

use aes_gcm::aead::stream::{DecryptorBE32, EncryptorBE32};

use super::{
    BackupHeader, FORMAT_VERSION, HEADER_LEN, MIN_ENCRYPTED_LEN, STREAM_VERSION, TAG_LEN,
    active_encryption_iterations, auth_error, decrypt_v1, parse_header, validate_passphrase,
};
use crate::backup::snapshot::{MAX_TOTAL_UNCOMPRESSED_BYTES, check_output_size};
use crate::error::{AppError, AppResult};

pub(super) const PREFIX_LEN: usize = 7;
const CHUNK: usize = 1024 * 1024;

pub(in crate::backup) fn encrypt_stream(
    mut input: impl Read,
    mut output: impl Write,
    password: &str,
) -> AppResult<()> {
    validate_passphrase(password)?;
    let header = BackupHeader::fresh(STREAM_VERSION, active_encryption_iterations())?;
    let aad = header.encode();
    let mut stream = EncryptorBE32::from_aead(
        header.cipher(password),
        (&header.nonce[..PREFIX_LEN]).into(),
    );
    output.write_all(&aad)?;
    let mut written = HEADER_LEN as u64;
    let mut record = Vec::with_capacity(CHUNK + TAG_LEN);
    loop {
        record.clear();
        // A short read does not imply EOF. Fill the record unless the input ends.
        input.by_ref().take(CHUNK as u64).read_to_end(&mut record)?;
        written += (record.len() + TAG_LEN) as u64;
        check_output_size(written, MAX_TOTAL_UNCOMPRESSED_BYTES)?;
        let failed = |_| AppError::export_failed("Failed to encrypt .ksbackup record");
        if record.len() < CHUNK {
            stream
                .encrypt_last_in_place(&aad, &mut record)
                .map_err(failed)?;
            output.write_all(&record)?;
            return Ok(());
        }
        stream
            .encrypt_next_in_place(&aad, &mut record)
            .map_err(failed)?;
        output.write_all(&record)?;
    }
}

/// Never expose the temporary ZIP to inspection or restore until the entire
/// input (including its final record) has authenticated. The file is unnamed
/// on Unix and delete-on-close with exclusive access on Windows.
pub(in crate::backup) fn decrypt_file(input: File, password: &str) -> AppResult<File> {
    validate_passphrase(password)?;
    let oversized =
        || AppError::invalid_input("Backup file exceeds maximum supported size (2 GiB)");
    if input.metadata()?.len() > MAX_TOTAL_UNCOMPRESSED_BYTES {
        return Err(oversized());
    }
    // Retain a hard limit even if the file grows after the metadata check.
    let mut source = input.take(MAX_TOTAL_UNCOMPRESSED_BYTES + 1);
    let mut prefix = [0; MIN_ENCRYPTED_LEN];
    source
        .read_exact(&mut prefix)
        .map_err(|err| match err.kind() {
            ErrorKind::UnexpectedEof => auth_error(),
            _ => err.into(),
        })?;
    let header = parse_header(&prefix)?;
    let mut body = prefix[HEADER_LEN..].chain(&mut source);
    let mut zip = tempfile::tempfile()?;
    if header.version == FORMAT_VERSION {
        // Legacy v1 has one tag for the entire payload. Authenticate in place.
        let mut payload = Vec::new();
        body.read_to_end(&mut payload)?;
        zip.write_all(&decrypt_v1(&header, payload, password)?)?;
    } else {
        decrypt_records(&header, body, &mut zip, password)?;
    }
    if source.limit() == 0 {
        return Err(oversized());
    }
    zip.rewind()?;
    Ok(zip)
}

pub(super) fn decrypt_records(
    header: &BackupHeader,
    mut input: impl Read,
    mut output: impl Write,
    password: &str,
) -> AppResult<()> {
    let aad = header.encode();
    let mut stream = DecryptorBE32::from_aead(
        header.cipher(password),
        (&header.nonce[..PREFIX_LEN]).into(),
    );
    let mut record = Vec::with_capacity(CHUNK + TAG_LEN);
    loop {
        record.clear();
        input
            .by_ref()
            .take((CHUNK + TAG_LEN) as u64)
            .read_to_end(&mut record)?;
        if record.len() < CHUNK + TAG_LEN {
            stream
                .decrypt_last_in_place(&aad, &mut record)
                .map_err(|_| auth_error())?;
            output.write_all(&record)?;
            return Ok(());
        }
        stream
            .decrypt_next_in_place(&aad, &mut record)
            .map_err(|_| auth_error())?;
        output.write_all(&record)?;
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;
    use crate::backup::crypto::decrypt_bytes;
    use crate::backup::snapshot::write_atomic_backup;

    #[test]
    fn reads_independent_v1_fixture_through_local_file_path() {
        // Generated with Node's crypto.pbkdf2Sync and createCipheriv("aes-256-gcm"),
        // 100,000 iterations, salt 01..10, nonce 11..1c and the v1 header as AAD.
        let bytes = STANDARD
            .decode(concat!(
                "S1NCSwABAAAAAYagAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRob",
                "HPWf0km4qzaMYYGaOqzHKVYN4QDAp15RmhMD9iHsulmSWkFL/nke"
            ))
            .unwrap();
        let mut input = tempfile::tempfile().unwrap();
        input.write_all(&bytes).unwrap();
        input.rewind().unwrap();
        let mut zip = decrypt_file(input, "v1-test").unwrap();
        let mut plaintext = Vec::new();
        zip.read_to_end(&mut plaintext).unwrap();
        assert_eq!(plaintext, b"KnowStar legacy backup");
    }

    #[test]
    fn exact_boundary_and_empty_payload_require_authenticated_final_tag() {
        for len in [0, CHUNK] {
            let plaintext = vec![0xa5; len];
            let mut bytes = Vec::new();
            encrypt_stream(&plaintext[..], &mut bytes, "pw").unwrap();
            assert_eq!(bytes.len(), 40 + len + 16 * (1 + len / CHUNK));
            assert_eq!(decrypt_bytes(&bytes, "pw").unwrap().1, plaintext);
            bytes.truncate(bytes.len() - 16);
            assert_eq!(
                decrypt_bytes(&bytes, "pw").unwrap_err().code,
                "backup_auth_failed"
            );
        }
    }

    #[test]
    fn interrupted_export_after_first_record_preserves_previous_backup_and_cleans_temp() {
        struct ReadFailure;
        impl Read for ReadFailure {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("interrupted ZIP source"))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("latest.ksbackup");
        std::fs::write(&path, b"previous").unwrap();
        let source = io::repeat(0xa5).take(CHUNK as u64).chain(ReadFailure);
        let failure = write_atomic_backup(&path, |file| {
            let result = encrypt_stream(source, &mut *file, "pw");
            assert_eq!(file.metadata()?.len(), (40 + CHUNK + 16) as u64);
            result
        })
        .unwrap_err();
        assert!(failure.message.contains("interrupted ZIP source"));
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
