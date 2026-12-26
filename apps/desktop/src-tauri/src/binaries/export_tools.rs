use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zip::ZipArchive;

use crate::binaries::http::{HttpDownloadSpec, build_github_urls, download_file};
use crate::error::{AppError, AppResult};
use crate::export::discovery::{current_target_triple, probe_version};

pub const TYPST_VERSION: &str = "0.15.1";
pub const PANDOC_VERSION: &str = "3.10.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportToolKind {
    Pandoc,
    Typst,
}

impl ExportToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pandoc => "pandoc",
            Self::Typst => "typst",
        }
    }

    pub fn parse(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pandoc" => Ok(Self::Pandoc),
            "typst" => Ok(Self::Typst),
            other => Err(AppError::invalid_input(format!(
                "Unsupported export tool '{other}' (expected 'pandoc' or 'typst')"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
    TarXz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportToolArchiveSpec {
    pub tool: ExportToolKind,
    pub version: &'static str,
    pub target_triple: &'static str,
    pub archive_name: &'static str,
    pub format: ArchiveFormat,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

impl ExportToolArchiveSpec {
    pub fn canonical_url(&self) -> String {
        match self.tool {
            ExportToolKind::Typst => format!(
                "https://github.com/typst/typst/releases/download/v{}/{}",
                self.version, self.archive_name
            ),
            ExportToolKind::Pandoc => format!(
                "https://github.com/jgm/pandoc/releases/download/{}/{}",
                self.version, self.archive_name
            ),
        }
    }

    pub fn binary_exe_suffix(&self) -> &'static str {
        if self.target_triple.contains("windows") {
            ".exe"
        } else {
            ""
        }
    }

    pub fn archive_binary_basename(&self) -> String {
        format!("{}{}", self.tool.as_str(), self.binary_exe_suffix())
    }

    pub fn installed_filename(&self) -> String {
        format!(
            "{}-{}{}",
            self.tool.as_str(),
            self.target_triple,
            self.binary_exe_suffix()
        )
    }
}

/// Official pinned SHA-256 manifest across all 6 target triples (11 distinct upstream archives;
/// Windows ARM64 shares `pandoc-3.10.1-windows-x86_64.zip` via Windows 11 x64 emulation).
pub const OFFICIAL_EXPORT_TOOL_SPECS: &[ExportToolArchiveSpec] = &[
    // Typst 0.15.1 (6 target triples)
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "x86_64-pc-windows-msvc",
        archive_name: "typst-x86_64-pc-windows-msvc.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 22_463_684,
        sha256: "19ce3551153c2fe7ee9fa2f95208310c8f4d3209fedb699e0333faf8913f6736",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "aarch64-pc-windows-msvc",
        archive_name: "typst-aarch64-pc-windows-msvc.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 21_246_627,
        sha256: "4ab28e1b71ec3184d38d580ab797f499b6770d952b6b19167be5cea5c2662e14",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "aarch64-apple-darwin",
        archive_name: "typst-aarch64-apple-darwin.tar.xz",
        format: ArchiveFormat::TarXz,
        size_bytes: 14_438_168,
        sha256: "48f62ed034aa3a7978309579ac6ca00045e2ef0da73114e8af27cfd8e74dc05a",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "x86_64-apple-darwin",
        archive_name: "typst-x86_64-apple-darwin.tar.xz",
        format: ArchiveFormat::TarXz,
        size_bytes: 15_635_600,
        sha256: "7f9fdd9584866245de9a79e0add8f9236fae6f40a8a45e2c4771ccc14db4e0fa",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "x86_64-unknown-linux-gnu",
        archive_name: "typst-x86_64-unknown-linux-musl.tar.xz",
        format: ArchiveFormat::TarXz,
        size_bytes: 17_462_992,
        sha256: "a6d077d0a95eed5a2eba715b2dae06be954f624ccbf85758a03f389ded33118c",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Typst,
        version: TYPST_VERSION,
        target_triple: "aarch64-unknown-linux-gnu",
        archive_name: "typst-aarch64-unknown-linux-musl.tar.xz",
        format: ArchiveFormat::TarXz,
        size_bytes: 16_216_812,
        sha256: "5aa8d74a3d906e60ea12a66ac2f37f8eef1b14cbad7182a745e393a10c23dcee",
    },
    // Pandoc 3.10.1 (6 target triples -> 5 distinct upstream archives)
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "x86_64-pc-windows-msvc",
        archive_name: "pandoc-3.10.1-windows-x86_64.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 41_675_076,
        sha256: "4725a1883e2171c2e181e6fd45003acb59ca4e9cbe031fdd3b79ef0d697d36aa",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "aarch64-pc-windows-msvc",
        archive_name: "pandoc-3.10.1-windows-x86_64.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 41_675_076,
        sha256: "4725a1883e2171c2e181e6fd45003acb59ca4e9cbe031fdd3b79ef0d697d36aa",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "aarch64-apple-darwin",
        archive_name: "pandoc-3.10.1-arm64-macOS.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 41_741_911,
        sha256: "8607160694a70ed9aa63776caa44acef3afb729c379c7c283724b7e27455bfda",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "x86_64-apple-darwin",
        archive_name: "pandoc-3.10.1-x86_64-macOS.zip",
        format: ArchiveFormat::Zip,
        size_bytes: 26_096_585,
        sha256: "76430dd0ce5305fc4b91d8c0d5c22a00c8d2197ad3cef3937f65048f087164f7",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "x86_64-unknown-linux-gnu",
        archive_name: "pandoc-3.10.1-linux-amd64.tar.gz",
        format: ArchiveFormat::TarGz,
        size_bytes: 34_873_851,
        sha256: "72948bf5784f560d5ad1876709daca27e0667f262da727bb33f77b58e52df2f5",
    },
    ExportToolArchiveSpec {
        tool: ExportToolKind::Pandoc,
        version: PANDOC_VERSION,
        target_triple: "aarch64-unknown-linux-gnu",
        archive_name: "pandoc-3.10.1-linux-arm64.tar.gz",
        format: ArchiveFormat::TarGz,
        size_bytes: 37_328_794,
        sha256: "cd3963da375793a4804c65ae538b4f7b9c23f87cac7f6c74a1cf5e2fff7e8d59",
    },
];

pub fn lookup_tool_spec(
    tool: ExportToolKind,
    target_triple: &str,
) -> AppResult<ExportToolArchiveSpec> {
    OFFICIAL_EXPORT_TOOL_SPECS
        .iter()
        .copied()
        .find(|s| s.tool == tool && s.target_triple == target_triple)
        .ok_or_else(|| {
            AppError::unsupported_format(format!(
                "No official {} archive available for target triple '{target_triple}'",
                tool.as_str()
            ))
        })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportToolDownloadProgress {
    pub tool: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledExportTool {
    pub tool: ExportToolKind,
    pub path: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportToolsDownloadResult {
    pub installed: Vec<InstalledExportTool>,
}

/// Validates an archive member path against Zip-Slip (`..`), rooted paths (`/`, `\`),
/// Windows drive/UNC prefixes (`C:`), and embedded NUL bytes, returning `(depth, basename)`.
fn validate_archive_member_path(raw_name: &str) -> AppResult<(usize, String)> {
    if raw_name.contains('\0') {
        return Err(AppError::invalid_input(
            "Unsafe NUL byte in archive member path",
        ));
    }
    let normalized = raw_name.replace('\\', "/");
    if normalized.starts_with('/')
        || (normalized.len() >= 2 && normalized.as_bytes()[1] == b':')
    {
        return Err(AppError::invalid_input(format!(
            "Unsafe rooted archive member blocked: {raw_name}"
        )));
    }

    let mut normal_segments: Vec<&str> = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(os) => {
                let seg = os.to_str().ok_or_else(|| {
                    AppError::invalid_input("Invalid UTF-8 in archive member path")
                })?;
                if seg.contains(':') {
                    return Err(AppError::invalid_input(format!(
                        "Unsafe drive prefix in archive member blocked: {raw_name}"
                    )));
                }
                normal_segments.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::invalid_input(format!(
                    "Unsafe Zip-Slip archive member blocked: {raw_name}"
                )));
            }
        }
    }

    let basename = normal_segments
        .last()
        .copied()
        .unwrap_or("")
        .to_string();
    let parent_depth = normal_segments.len().saturating_sub(1);
    Ok((parent_depth, basename))
}

/// Validates that an intra-archive symlink target does not escape the archive root.
fn validate_symlink_target_stays_within_archive(
    entry_parent_depth: usize,
    raw_link_target: &str,
    member_name: &str,
) -> AppResult<()> {
    let link_norm = raw_link_target.trim().replace('\\', "/");
    if link_norm.is_empty()
        || link_norm.contains('\0')
        || link_norm.starts_with('/')
        || (link_norm.len() >= 2 && link_norm.as_bytes()[1] == b':')
    {
        return Err(AppError::invalid_input(format!(
            "Unsafe symlink entry in archive blocked: {member_name} -> {raw_link_target}"
        )));
    }

    let mut depth = entry_parent_depth as isize;
    for part in link_norm.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return Err(AppError::invalid_input(format!(
                        "Unsafe symlink escaping archive root blocked: {member_name} -> {raw_link_target}"
                    )));
                }
            }
            seg => {
                if seg.contains(':') {
                    return Err(AppError::invalid_input(format!(
                        "Unsafe symlink drive prefix blocked: {member_name} -> {raw_link_target}"
                    )));
                }
                depth += 1;
            }
        }
    }
    Ok(())
}

fn extract_binary_from_zip(
    archive_path: &Path,
    expected_basename: &str,
    out_binary_path: &Path,
) -> AppResult<()> {
    let file = File::open(archive_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to open ZIP archive {}: {e}",
            archive_path.display()
        ))
    })?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|e| {
        AppError::invalid_input(format!(
            "Corrupt ZIP archive {}: {e}",
            archive_path.display()
        ))
    })?;

    let mut matched_index: Option<usize> = None;

    // Pass 1: inspect & security-validate EVERY entry in the ZIP archive.
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|e| {
            AppError::invalid_input(format!("Failed reading ZIP member #{idx}: {e}"))
        })?;
        let raw_name = entry
            .name()
            .map_err(|e| {
                AppError::invalid_input(format!("Invalid UTF-8 ZIP member name #{idx}: {e}"))
            })?
            .into_owned();
        if raw_name.trim_matches('/').is_empty() {
            continue;
        }
        let (parent_depth, basename) = validate_archive_member_path(&raw_name)?;

        let is_unix_symlink = entry
            .unix_mode()
            .is_some_and(|mode| (mode & 0o170000) == 0o120000);
        if entry.is_symlink() || is_unix_symlink {
            let mut link_bytes = Vec::new();
            entry
                .by_ref()
                .take(4096)
                .read_to_end(&mut link_bytes)
                .map_err(|e| {
                    AppError::invalid_input(format!("Failed reading ZIP symlink {raw_name}: {e}"))
                })?;
            let link_str = String::from_utf8_lossy(&link_bytes);
            validate_symlink_target_stays_within_archive(parent_depth, &link_str, &raw_name)?;
            // Skip auxiliary intra-archive symlinks (e.g. `bin/pandoc-lua -> pandoc` on macOS).
            continue;
        }

        if entry.is_dir() || raw_name.ends_with('/') {
            continue;
        }

        if basename == expected_basename && matched_index.is_none() {
            matched_index = Some(idx);
        }
    }

    let target_idx = matched_index.ok_or_else(|| {
        AppError::export_failed(format!(
            "Binary '{expected_basename}' not found inside archive {}",
            archive_path.display()
        ))
    })?;

    let mut target_entry = archive.by_index(target_idx).map_err(|e| {
        AppError::export_failed(format!("Failed opening target ZIP entry: {e}"))
    })?;
    write_stream_to_staged_binary(&mut target_entry, out_binary_path)
}

fn extract_binary_from_tar_reader<R: Read>(
    reader: R,
    archive_label: &str,
    expected_basename: &str,
    out_binary_path: &Path,
) -> AppResult<()> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive.entries().map_err(|e| {
        AppError::invalid_input(format!("Invalid TAR header in {archive_label}: {e}"))
    })?;

    let mut extracted = false;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| {
            AppError::invalid_input(format!("Corrupt TAR entry in {archive_label}: {e}"))
        })?;

        // Check raw header path bytes BEFORE calling `entry.path()` so `..` or rooted paths
        // embedded in raw tar headers are always caught and reported deterministically.
        let raw_path_bytes = entry.path_bytes();
        let raw_path = std::str::from_utf8(&raw_path_bytes).map_err(|_| {
            AppError::invalid_input(format!("Non-UTF8 TAR member path in {archive_label}"))
        })?;
        let trimmed = raw_path.trim_matches('\0');
        if trimmed.is_empty() || trimmed == "." || trimmed == "./" {
            continue;
        }
        let (parent_depth, basename) = validate_archive_member_path(trimmed)?;

        let entry_type = entry.header().entry_type();
        if matches!(
            entry_type,
            tar::EntryType::Char | tar::EntryType::Block | tar::EntryType::Fifo
        ) {
            return Err(AppError::invalid_input(format!(
                "Unsafe special device/FIFO member blocked in {archive_label}: {trimmed}"
            )));
        }

        if entry_type == tar::EntryType::Symlink {
            if let Some(link_bytes) = entry.link_name_bytes() {
                let link_str = String::from_utf8_lossy(&link_bytes);
                validate_symlink_target_stays_within_archive(parent_depth, &link_str, trimmed)?;
            }
            continue;
        }

        if entry_type == tar::EntryType::Link {
            if let Some(link_bytes) = entry.link_name_bytes() {
                let link_str = std::str::from_utf8(&link_bytes).map_err(|_| {
                    AppError::invalid_input("Non-UTF8 TAR hardlink target")
                })?;
                let _ = validate_archive_member_path(link_str)?;
            }
            continue;
        }

        if !matches!(
            entry_type,
            tar::EntryType::Regular | tar::EntryType::Continuous
        ) {
            continue;
        }

        if !extracted && basename == expected_basename {
            write_stream_to_staged_binary(&mut entry, out_binary_path)?;
            extracted = true;
        }
    }

    if !extracted {
        return Err(AppError::export_failed(format!(
            "Binary '{expected_basename}' not found inside archive {archive_label}"
        )));
    }
    Ok(())
}

fn extract_binary_from_tar_gz(
    archive_path: &Path,
    expected_basename: &str,
    out_binary_path: &Path,
) -> AppResult<()> {
    let file = File::open(archive_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to open .tar.gz archive {}: {e}",
            archive_path.display()
        ))
    })?;
    let gz = GzDecoder::new(BufReader::with_capacity(64 * 1024, file));
    extract_binary_from_tar_reader(
        gz,
        &archive_path.display().to_string(),
        expected_basename,
        out_binary_path,
    )
}

fn extract_binary_from_tar_xz(
    archive_path: &Path,
    expected_basename: &str,
    out_binary_path: &Path,
    temp_tar_path: &Path,
) -> AppResult<()> {
    {
        let xz_file = File::open(archive_path).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to open .tar.xz archive {}: {e}",
                archive_path.display()
            ))
        })?;
        let tar_out = File::create(temp_tar_path).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create temporary TAR staging file {}: {e}",
                temp_tar_path.display()
            ))
        })?;
        let mut reader = BufReader::with_capacity(64 * 1024, xz_file);
        let mut writer = BufWriter::with_capacity(64 * 1024, tar_out);
        lzma_rs::xz_decompress(&mut reader, &mut writer).map_err(|e| {
            AppError::invalid_input(format!(
                "Failed to decompress .tar.xz archive {}: {e}",
                archive_path.display()
            ))
        })?;
        writer.flush().map_err(|e| {
            AppError::export_failed(format!("Failed flushing decompressed TAR stream: {e}"))
        })?;
    }

    let tar_file = File::open(temp_tar_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed reopening decompressed TAR {}: {e}",
            temp_tar_path.display()
        ))
    })?;
    let res = extract_binary_from_tar_reader(
        BufReader::with_capacity(64 * 1024, tar_file),
        &archive_path.display().to_string(),
        expected_basename,
        out_binary_path,
    );
    let _ = fs::remove_file(temp_tar_path);
    res
}

fn write_stream_to_staged_binary<R: Read>(reader: &mut R, out_binary_path: &Path) -> AppResult<()> {
    if let Some(parent) = out_binary_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            AppError::export_failed(format!(
                "Failed creating binary staging directory {}: {e}",
                parent.display()
            ))
        })?;
    }

    {
        let out_file = File::create(out_binary_path).map_err(|e| {
            AppError::export_failed(format!(
                "Failed creating staged binary {}: {e}",
                out_binary_path.display()
            ))
        })?;
        let mut writer = BufWriter::with_capacity(64 * 1024, out_file);
        std::io::copy(reader, &mut writer).map_err(|e| {
            AppError::export_failed(format!(
                "Failed extracting binary to {}: {e}",
                out_binary_path.display()
            ))
        })?;
        writer.flush().map_err(|e| {
            AppError::export_failed(format!("Failed flushing extracted binary: {e}"))
        })?;
        let inner = writer.into_inner().map_err(|e| {
            AppError::export_failed(format!("Failed finalizing extracted binary: {}", e.error()))
        })?;
        let _ = inner.sync_all();
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(out_binary_path, fs::Permissions::from_mode(0o755)).map_err(|e| {
            AppError::export_failed(format!(
                "Failed setting 0o755 permissions on {}: {e}",
                out_binary_path.display()
            ))
        })?;
    }

    Ok(())
}

pub fn extract_archive_binary(
    archive_path: &Path,
    format: ArchiveFormat,
    expected_basename: &str,
    out_binary_path: &Path,
) -> AppResult<()> {
    match format {
        ArchiveFormat::Zip => {
            extract_binary_from_zip(archive_path, expected_basename, out_binary_path)
        }
        ArchiveFormat::TarGz => {
            extract_binary_from_tar_gz(archive_path, expected_basename, out_binary_path)
        }
        ArchiveFormat::TarXz => {
            let temp_tar = out_binary_path.with_extension(format!("xz-{}.tar", Uuid::now_v7()));
            let res = extract_binary_from_tar_xz(
                archive_path,
                expected_basename,
                out_binary_path,
                &temp_tar,
            );
            let _ = fs::remove_file(&temp_tar);
            res
        }
    }
}

pub async fn download_export_tools(
    data_dir: &Path,
    tools: Vec<ExportToolKind>,
    force: bool,
    cancel: CancellationToken,
    on_progress: impl Fn(ExportToolDownloadProgress) + Send + Sync,
) -> AppResult<ExportToolsDownloadResult> {
    let target_triple = current_target_triple();
    let requested = normalize_requested_tools(tools);
    let mut specs_with_urls = Vec::with_capacity(requested.len());
    for tool in requested {
        let spec = lookup_tool_spec(tool, target_triple)?;
        let urls = build_github_urls(&spec.canonical_url());
        specs_with_urls.push((spec, urls));
    }

    download_export_tool_specs(data_dir, &specs_with_urls, force, cancel, on_progress).await
}

fn normalize_requested_tools(tools: Vec<ExportToolKind>) -> Vec<ExportToolKind> {
    if tools.is_empty() {
        return vec![ExportToolKind::Pandoc, ExportToolKind::Typst];
    }
    let mut seen = HashSet::new();
    let mut ordered = Vec::with_capacity(tools.len());
    for t in tools {
        if seen.insert(t) {
            ordered.push(t);
        }
    }
    ordered
}

async fn install_staged_binary(
    staged_bin: &Path,
    dest_bin: &Path,
    tool: ExportToolKind,
    cancel: &CancellationToken,
) -> AppResult<()> {
    // Windows can keep the just-probed executable locked briefly after --version exits.
    // Both paths are in the same directory. Never unlink a working tool to force a rename.
    let mut delays_ms = [50, 100, 200, 400, 800, 1000, 1000, 1000].into_iter();
    let failure = loop {
        if cancel.is_cancelled() {
            break AppError::cancelled("Download cancelled");
        }
        let Err(err) = tokio::fs::rename(staged_bin, dest_bin).await else {
            return Ok(());
        };
        // A locked source returns ERROR_SHARING_VIOLATION or ERROR_LOCK_VIOLATION.
        // Replacing a locked destination can instead return ERROR_ACCESS_DENIED.
        if !cfg!(windows) || !matches!(err.raw_os_error(), Some(5 | 32 | 33)) {
            break AppError::export_failed(format!(
                "Failed to install {} to {}: {err}",
                tool.as_str(),
                dest_bin.display()
            ));
        }
        let Some(delay) = delays_ms.next() else {
            break AppError::export_tool_busy(format!(
                "Cannot replace {} at {}: {err}",
                tool.as_str(),
                dest_bin.display()
            ));
        };
        tokio::select! {
            _ = cancel.cancelled() => break AppError::cancelled("Download cancelled"),
            _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
        }
    };
    let _ = tokio::fs::remove_file(staged_bin).await;
    Err(failure)
}

pub async fn download_export_tool_specs(
    data_dir: &Path,
    items: &[(ExportToolArchiveSpec, Vec<String>)],
    force: bool,
    cancel: CancellationToken,
    on_progress: impl Fn(ExportToolDownloadProgress) + Send + Sync,
) -> AppResult<ExportToolsDownloadResult> {
    let bin_dir = data_dir.join("binaries");
    let cache_dir = bin_dir.join(".downloads");
    tokio::fs::create_dir_all(&cache_dir).await.map_err(|e| {
        AppError::export_failed(format!(
            "Failed to create binaries download directory {}: {e}",
            cache_dir.display()
        ))
    })?;

    let mut installed = Vec::with_capacity(items.len());

    for (spec, urls) in items {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Download cancelled"));
        }

        let tool_name = spec.tool.as_str().to_string();
        let dest_bin = bin_dir.join(spec.installed_filename());

        // Skip re-downloading if already installed in `{data_dir}/binaries/` and healthy unless `force`.
        if !force
            && dest_bin.is_file()
            && let Some(existing_ver) = probe_version(&dest_bin).await
        {
            on_progress(ExportToolDownloadProgress {
                tool: tool_name,
                stage: "ready".to_string(),
                downloaded_bytes: spec.size_bytes,
                total_bytes: Some(spec.size_bytes),
                percent: 100,
            });
            installed.push(InstalledExportTool {
                tool: spec.tool,
                path: dest_bin,
                version: existing_ver,
            });
            continue;
        }

        let archive_dest = cache_dir.join(spec.archive_name);
        let mut dl_spec = HttpDownloadSpec::new(spec.archive_name, urls, &archive_dest);
        dl_spec.expected_sha256 = Some(spec.sha256);
        dl_spec.total_size_hint = Some(spec.size_bytes);
        dl_spec.min_bytes = 64;

        let tool_for_cb = tool_name.clone();
        download_file(&dl_spec, &cancel, |ev| {
            on_progress(ExportToolDownloadProgress {
                tool: tool_for_cb.clone(),
                stage: "downloading".to_string(),
                downloaded_bytes: ev.downloaded_bytes,
                total_bytes: ev.total_bytes,
                percent: ev.percent,
            });
        })
        .await?;

        if cancel.is_cancelled() {
            let _ = tokio::fs::remove_file(&archive_dest).await;
            return Err(AppError::cancelled("Download cancelled"));
        }

        on_progress(ExportToolDownloadProgress {
            tool: tool_name.clone(),
            stage: "verifying".to_string(),
            downloaded_bytes: spec.size_bytes,
            total_bytes: Some(spec.size_bytes),
            percent: 100,
        });

        let staged_bin = bin_dir.join(format!(
            ".{}-{}.{}.tmp{}",
            spec.tool.as_str(),
            spec.target_triple,
            Uuid::now_v7(),
            spec.binary_exe_suffix()
        ));

        let archive_for_extract = archive_dest.clone();
        let format = spec.format;
        let expected_base = spec.archive_binary_basename();
        let staged_for_extract = staged_bin.clone();

        let extract_res = tokio::task::spawn_blocking(move || {
            extract_archive_binary(
                &archive_for_extract,
                format,
                &expected_base,
                &staged_for_extract,
            )
        })
        .await
        .map_err(|e| AppError::export_failed(format!("Archive extraction task failed: {e}")))?;

        // Archive was verified by SHA-256; remove downloaded archive regardless of extraction outcome.
        let _ = tokio::fs::remove_file(&archive_dest).await;

        if let Err(err) = extract_res {
            let _ = tokio::fs::remove_file(&staged_bin).await;
            return Err(err);
        }

        if cancel.is_cancelled() {
            let _ = tokio::fs::remove_file(&staged_bin).await;
            return Err(AppError::cancelled("Download cancelled"));
        }

        let Some(version) = probe_version(&staged_bin).await else {
            let _ = tokio::fs::remove_file(&staged_bin).await;
            return Err(AppError::export_failed(format!(
                "Extracted {} binary failed '--version' smoke verification",
                spec.tool.as_str()
            )));
        };

        install_staged_binary(&staged_bin, &dest_bin, spec.tool, &cancel).await?;

        on_progress(ExportToolDownloadProgress {
            tool: tool_name,
            stage: "ready".to_string(),
            downloaded_bytes: spec.size_bytes,
            total_bytes: Some(spec.size_bytes),
            percent: 100,
        });

        installed.push(InstalledExportTool {
            tool: spec.tool,
            path: dest_bin,
            version,
        });
    }

    let _ = tokio::fs::remove_dir(&cache_dir).await;
    Ok(ExportToolsDownloadResult { installed })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex, OnceLock};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zip::CompressionMethod;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use crate::binaries::http::encode_hex_lower;

    use super::*;

    fn sha256_hex(data: &[u8]) -> String {
        encode_hex_lower(&Sha256::digest(data))
    }

    #[tokio::test]
    async fn install_missing_stage_never_deletes_working_binary() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("pandoc");
        fs::write(&dest, b"working").unwrap();
        let err = install_staged_binary(
            &dir.path().join("missing"),
            &dest,
            ExportToolKind::Pandoc,
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "export_failed");
        assert_eq!(fs::read(dest).unwrap(), b"working");
    }

    #[tokio::test]
    async fn install_cancelled_after_verification_discards_only_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typst");
        let staged = dir.path().join(".typst.tmp");
        fs::write(&dest, b"working").unwrap();
        fs::write(&staged, b"new").unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = install_staged_binary(&staged, &dest, ExportToolKind::Typst, &cancel)
            .await
            .unwrap_err();
        assert_eq!(err.code, "cancelled");
        assert_eq!(fs::read(dest).unwrap(), b"working");
        assert!(!staged.exists());
    }

    #[cfg(windows)]
    fn deny_rename(path: &Path) -> File {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        File::options().read(true).share_mode(3).open(path).unwrap()
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn install_retries_windows_sharing_violation_on_newly_probed_exe() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typst.exe");
        let staged = dir.path().join(".typst.tmp.exe");
        fs::write(&staged, b"verified").unwrap();
        let lock = deny_rename(&staged);
        assert_eq!(
            fs::rename(&staged, &dest).unwrap_err().raw_os_error(),
            Some(32)
        );
        let cancel = CancellationToken::new();
        let install = install_staged_binary(&staged, &dest, ExportToolKind::Typst, &cancel);
        tokio::pin!(install);
        tokio::select! {
            result = &mut install => panic!("install finished while locked: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
        drop(lock);
        install.await.unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"verified");
        assert!(!staged.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn install_cancel_during_windows_retry_preserves_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typst.exe");
        let staged = dir.path().join(".typst.tmp.exe");
        fs::write(&dest, b"working").unwrap();
        fs::write(&staged, b"new").unwrap();
        let lock = deny_rename(&dest);
        let cancel = CancellationToken::new();
        let install = install_staged_binary(&staged, &dest, ExportToolKind::Typst, &cancel);
        tokio::pin!(install);
        tokio::select! {
            result = &mut install => panic!("install finished while locked: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(150)) => cancel.cancel(),
        }
        let err = install.await.unwrap_err();
        drop(lock);
        assert_eq!(err.code, "cancelled");
        assert_eq!(fs::read(&dest).unwrap(), b"working");
        assert!(!staged.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn install_busy_windows_target_keeps_old_tool_and_reports_occupancy() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typst.exe");
        let staged = dir.path().join(".typst.tmp.exe");
        fs::write(&dest, b"working").unwrap();
        fs::write(&staged, b"new").unwrap();
        let _lock = deny_rename(&dest);
        let cancel = CancellationToken::new();
        let err = install_staged_binary(&staged, &dest, ExportToolKind::Typst, &cancel)
            .await
            .unwrap_err();
        assert_eq!(err.code, "export_tool_busy");
        assert!(err.message.contains("typst"), "{err:?}");
        assert_eq!(fs::read(&dest).unwrap(), b"working");
        assert!(!staged.exists());
    }

    /// Compiles a tiny real native executable once per test process so `--version` smoke
    /// verification runs genuinely on Windows (`.exe`), macOS, and Linux.
    fn dummy_working_binary_bytes() -> &'static [u8] {
        static BIN: OnceLock<Vec<u8>> = OnceLock::new();
        BIN.get_or_init(|| {
            let tmp = tempfile::tempdir().unwrap();
            let src = tmp.path().join("dummy_tool.rs");
            let out = tmp.path().join(if cfg!(windows) {
                "dummy_tool.exe"
            } else {
                "dummy_tool"
            });
            std::fs::write(&src, "fn main() { println!(\"mock-tool 0.15.1-test\"); }\n").unwrap();
            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
            let status = std::process::Command::new(rustc)
                .arg("--edition=2021")
                .arg(&src)
                .arg("-o")
                .arg(&out)
                .status()
                .expect("rustc must be available during cargo test");
            assert!(status.success(), "rustc failed to compile dummy test tool");
            std::fs::read(&out).unwrap()
        })
    }

    fn build_zip_archive(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut cursor);
            for &(name, data, unix_mode) in entries {
                let mut opts =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
                if let Some(mode) = unix_mode {
                    if (mode & 0o170000) == 0o120000 {
                        let target = std::str::from_utf8(data).unwrap();
                        zw.add_symlink(name, target, opts).unwrap();
                        continue;
                    }
                    opts = opts.unix_permissions(mode);
                }
                zw.start_file(name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn build_tar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for &(name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            builder.append_data(&mut header, name, data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn build_tar_gz_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let tar_bytes = build_tar_bytes(entries);
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&tar_bytes).unwrap();
        enc.finish().unwrap()
    }

    fn build_tar_xz_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let tar_bytes = build_tar_bytes(entries);
        let mut reader = Cursor::new(tar_bytes);
        let mut out = Vec::new();
        lzma_rs::xz_compress(&mut reader, &mut out).unwrap();
        out
    }

    async fn serve_single_archive(bytes: Vec<u8>) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = socket.read(&mut req_buf).await;
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            socket.write_all(hdr.as_bytes()).await.unwrap();
            socket.write_all(&bytes).await.unwrap();
        });
        (format!("http://{addr}/archive"), handle)
    }

    #[test]
    fn official_manifest_pins_all_11_verified_sha256_digests_across_6_triples() {
        let triples = [
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ];
        for triple in triples {
            let typst = lookup_tool_spec(ExportToolKind::Typst, triple).unwrap();
            let pandoc = lookup_tool_spec(ExportToolKind::Pandoc, triple).unwrap();
            assert_eq!(typst.version, "0.15.1");
            assert_eq!(pandoc.version, "3.10.1");
            assert_eq!(typst.sha256.len(), 64);
            assert_eq!(pandoc.sha256.len(), 64);
        }

        let mut distinct: BTreeMap<&str, &str> = BTreeMap::new();
        for spec in OFFICIAL_EXPORT_TOOL_SPECS {
            if let Some(prev) = distinct.insert(spec.archive_name, spec.sha256) {
                assert_eq!(prev, spec.sha256);
            }
        }
        assert_eq!(distinct.len(), 11, "expected 11 distinct upstream archives");
    }

    #[tokio::test]
    async fn downloads_verifies_sha256_extracts_and_smoke_tests_zip_tar_gz_and_tar_xz() {
        let bin_bytes = dummy_working_binary_bytes();
        let triple = current_target_triple();
        let ext = if triple.contains("windows") { ".exe" } else { "" };

        // 1. `.zip` (including a benign intra-archive Unix symlink `bin/pandoc-lua -> pandoc` like macOS Pandoc!)
        let pandoc_entry = format!("pandoc-3.10.1/bin/pandoc{ext}");
        let zip_bytes = build_zip_archive(&[
            ("pandoc-3.10.1/README.txt", b"Pandoc readme", Some(0o100644)),
            ("pandoc-3.10.1/bin/pandoc-lua", b"pandoc", Some(0o120777)),
            (&pandoc_entry, bin_bytes, Some(0o100755)),
        ]);
        let zip_sha: &'static str = Box::leak(sha256_hex(&zip_bytes).into_boxed_str());
        let (zip_url, zip_srv) = serve_single_archive(zip_bytes.clone()).await;

        // 2. `.tar.xz` (streamed via `lzma_rs` -> temp `.tar` -> `tar::Archive`)
        let typst_entry = format!("typst-{triple}/typst{ext}");
        let xz_bytes = build_tar_xz_archive(&[
            (&format!("typst-{triple}/LICENSE"), b"Apache-2.0"),
            (&typst_entry, bin_bytes),
        ]);
        let xz_sha: &'static str = Box::leak(sha256_hex(&xz_bytes).into_boxed_str());
        let (xz_url, xz_srv) = serve_single_archive(xz_bytes.clone()).await;

        let dir = tempfile::tempdir().unwrap();
        let specs = vec![
            (
                ExportToolArchiveSpec {
                    tool: ExportToolKind::Pandoc,
                    version: PANDOC_VERSION,
                    target_triple: triple,
                    archive_name: "pandoc-test.zip",
                    format: ArchiveFormat::Zip,
                    size_bytes: zip_bytes.len() as u64,
                    sha256: zip_sha,
                },
                vec![zip_url],
            ),
            (
                ExportToolArchiveSpec {
                    tool: ExportToolKind::Typst,
                    version: TYPST_VERSION,
                    target_triple: triple,
                    archive_name: "typst-test.tar.xz",
                    format: ArchiveFormat::TarXz,
                    size_bytes: xz_bytes.len() as u64,
                    sha256: xz_sha,
                },
                vec![xz_url],
            ),
        ];

        let stages = Arc::new(Mutex::new(Vec::new()));
        let stages_cb = Arc::clone(&stages);
        let res = download_export_tool_specs(
            dir.path(),
            &specs,
            false,
            CancellationToken::new(),
            move |ev| {
                stages_cb.lock().unwrap().push((ev.tool, ev.stage, ev.percent));
            },
        )
        .await
        .unwrap();
        zip_srv.await.unwrap();
        xz_srv.await.unwrap();

        assert_eq!(res.installed.len(), 2);
        assert!(res.installed[0].path.is_file());
        assert!(res.installed[1].path.is_file());
        assert!(res.installed[0].version.contains("0.15.1-test"));
        assert!(res.installed[1].version.contains("0.15.1-test"));

        let recorded = stages.lock().unwrap().clone();
        assert!(recorded.iter().any(|(t, s, _)| t == "pandoc" && s == "downloading"));
        assert!(recorded.iter().any(|(t, s, _)| t == "pandoc" && s == "verifying"));
        assert!(recorded.iter().any(|(t, s, p)| t == "pandoc" && s == "ready" && *p == 100));
        assert!(recorded.iter().any(|(t, s, p)| t == "typst" && s == "ready" && *p == 100));

        // 3. Also test `.tar.gz` extraction directly
        let tgz_bytes = build_tar_gz_archive(&[(
            &format!("pandoc-3.10.1/bin/pandoc{ext}"),
            bin_bytes,
        )]);
        let tgz_path = dir.path().join("pandoc.tar.gz");
        let tgz_out = dir.path().join(format!("extracted-pandoc{ext}"));
        std::fs::write(&tgz_path, &tgz_bytes).unwrap();
        extract_archive_binary(
            &tgz_path,
            ArchiveFormat::TarGz,
            &format!("pandoc{ext}"),
            &tgz_out,
        )
        .unwrap();
        assert!(probe_version(&tgz_out).await.is_some());
    }

    #[test]
    fn rejects_zip_slip_traversal_and_escaping_symlinks_in_zip_and_tar() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Malicious ZIP containing `../../evil.dll` alongside `pandoc.exe`
        let bad_zip = build_zip_archive(&[
            ("../../evil.dll", b"malicious", None),
            ("pandoc-3.10.1/pandoc.exe", b"stub", None),
        ]);
        let bad_zip_path = dir.path().join("bad.zip");
        std::fs::write(&bad_zip_path, bad_zip).unwrap();
        let out_bin = dir.path().join("out_zip_pandoc.exe");
        let err = extract_archive_binary(
            &bad_zip_path,
            ArchiveFormat::Zip,
            "pandoc.exe",
            &out_bin,
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
        assert!(err.message.contains("Zip-Slip"), "unexpected: {err:?}");
        assert!(!out_bin.exists());

        // 2. Malicious ZIP symlink escaping archive root (`bin/link -> ../../etc/passwd`)
        let bad_sym_zip = build_zip_archive(&[
            ("bin/escape", b"../../etc/passwd", Some(0o120777)),
            ("bin/pandoc", b"stub", Some(0o100755)),
        ]);
        let bad_sym_path = dir.path().join("bad_sym.zip");
        std::fs::write(&bad_sym_path, bad_sym_zip).unwrap();
        let sym_err = extract_archive_binary(
            &bad_sym_path,
            ArchiveFormat::Zip,
            "pandoc",
            &out_bin,
        )
        .unwrap_err();
        assert_eq!(sym_err.code, "invalid_input");
        assert!(!out_bin.exists());

        // 3. Malicious raw TAR header containing `../../evil`
        let mut raw_tar = vec![0u8; 1024];
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(4);
        hdr.set_mode(0o755);
        hdr.set_entry_type(tar::EntryType::Regular);
        hdr.as_mut_bytes()[..10].copy_from_slice(b"../../evil");
        hdr.set_cksum();
        raw_tar[..512].copy_from_slice(hdr.as_bytes());
        raw_tar[512..516].copy_from_slice(b"evil");
        // Append two 512-byte zero EOF blocks
        raw_tar.extend_from_slice(&[0u8; 1024]);

        let tar_err = extract_binary_from_tar_reader(
            Cursor::new(raw_tar),
            "malicious.tar",
            "evil",
            &out_bin,
        )
        .unwrap_err();
        assert_eq!(tar_err.code, "invalid_input");
        assert!(tar_err.message.contains("Zip-Slip"), "unexpected: {tar_err:?}");
        assert!(!out_bin.exists());
    }
}
