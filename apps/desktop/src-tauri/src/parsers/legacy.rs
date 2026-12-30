use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::error::{AppError, AppResult};

use super::{NonPdfParseOptions, ParseProgressFn, RawParsedDocument, docx, fallback_title_for, pptx};

const DEFAULT_SOFFICE_TIMEOUT: Duration = Duration::from_secs(120);

/// Discovers LibreOffice `soffice` executable on `PATH` or standard OS install directories.
/// Setting `KS_DISABLE_SOFFICE=1` (or `true` / `yes`) disables discovery deterministically for tests.
pub fn find_soffice() -> Option<PathBuf> {
    if let Ok(disabled) = std::env::var("KS_DISABLE_SOFFICE")
        && matches!(
            disabled.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    {
        return None;
    }

    if let Some(path_os) = std::env::var_os("PATH") {
        let names: &[&str] = if cfg!(windows) {
            &[
                "soffice.exe",
                "soffice.cmd",
                "soffice.bat",
                "soffice",
                "libreoffice.exe",
                "libreoffice.cmd",
                "libreoffice.bat",
                "libreoffice",
            ]
        } else {
            &["soffice", "libreoffice"]
        };
        for dir in std::env::split_paths(&path_os) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let mut well_known: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let b = PathBuf::from(base);
                well_known.push(b.join("LibreOffice").join("program").join("soffice.exe"));
                well_known.push(
                    b.join("Programs")
                        .join("LibreOffice")
                        .join("program")
                        .join("soffice.exe"),
                );
            }
        }
        well_known.push(PathBuf::from(
            r"C:\Program Files\LibreOffice\program\soffice.exe",
        ));
    } else {
        well_known.push(PathBuf::from(
            "/Applications/LibreOffice.app/Contents/MacOS/soffice",
        ));
        if let Ok(home) = std::env::var("HOME") {
            well_known.push(
                PathBuf::from(home)
                    .join("Applications/LibreOffice.app/Contents/MacOS/soffice"),
            );
        }
        well_known.push(PathBuf::from("/usr/bin/soffice"));
        well_known.push(PathBuf::from("/usr/local/bin/soffice"));
        well_known.push(PathBuf::from("/snap/bin/libreoffice"));
    }

    well_known.into_iter().find(|p| p.is_file())
}

fn format_user_installation_uri(profile_dir: &Path) -> String {
    let canonical = profile_dir
        .canonicalize()
        .unwrap_or_else(|_| profile_dir.to_path_buf());
    let mut raw = canonical.to_string_lossy().replace('\\', "/");
    // Strip Windows verbatim UNC prefix `//?/` if added by `canonicalize()`.
    if let Some(stripped) = raw.strip_prefix("//?/") {
        raw = stripped.to_string();
    }
    let encoded = raw.replace(' ', "%20");
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn kill_child_process_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-9", &format!("-{pid}"), &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub(crate) fn run_soffice_headless_with_timeout(
    soffice: &Path,
    extra_args: &[String],
    timeout: Duration,
) -> AppResult<Output> {
    let profile_tmp = tempfile::Builder::new()
        .prefix("ks_lo_profile_")
        .tempdir()
        .map_err(|e| AppError::parse_failed(format!("Failed creating soffice profile dir: {e}")))?;
    let user_install_arg = format!(
        "-env:UserInstallation={}",
        format_user_installation_uri(profile_tmp.path())
    );

    let is_batch_shim = cfg!(windows)
        && soffice
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));

    let mut cmd = if is_batch_shim {
        let mut c = Command::new("cmd.exe");
        c.arg("/C").arg(soffice);
        c
    } else {
        Command::new(soffice)
    };

    cmd.arg(&user_install_arg)
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::parse_failed(format!("Failed spawning LibreOffice soffice: {e}")))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut out) = stdout_pipe {
            let _ = std::io::Read::read_to_end(out, &mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut err) = stderr_pipe {
            let _ = std::io::Read::read_to_end(err, &mut buf);
        }
        buf
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    kill_child_process_tree(&mut child);
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(AppError::parse_failed(format!(
                        "LibreOffice subprocess timed out after {:.1}s",
                        timeout.as_secs_f64()
                    )));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_child_process_tree(&mut child);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(AppError::parse_failed(format!(
                    "Failed waiting on LibreOffice subprocess: {e}"
                )));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn parse_legacy(
    opts: &NonPdfParseOptions,
    kind: &str,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let soffice = find_soffice().ok_or_else(|| {
        AppError::legacy_format_needs_libreoffice(format!(
            "LibreOffice (soffice) is required to parse legacy .{kind} files."
        ))
    })?;

    let target_ext = if kind == "ppt" { "pptx" } else { "docx" };
    let out_tmp = tempfile::Builder::new()
        .prefix("ks_legacy_conv_")
        .tempdir()
        .map_err(|e| AppError::parse_failed(format!("Failed creating legacy temp dir: {e}")))?;

    let args = vec![
        "--headless".to_string(),
        "--convert-to".to_string(),
        target_ext.to_string(),
        "--outdir".to_string(),
        out_tmp.path().to_string_lossy().into_owned(),
        opts.path.to_string_lossy().into_owned(),
    ];

    let output = run_soffice_headless_with_timeout(&soffice, &args, DEFAULT_SOFFICE_TIMEOUT)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::parse_failed(format!(
            "LibreOffice exited with status {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    let converted_path = std::fs::read_dir(out_tmp.path())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(target_ext))
        })
        .ok_or_else(|| {
            AppError::parse_failed(format!(
                "LibreOffice did not produce a .{target_ext} output file"
            ))
        })?;

    parse_converted(opts, kind, &converted_path, on_progress)
}

pub(super) fn parse_converted(
    opts: &NonPdfParseOptions,
    kind: &str,
    converted_path: &Path,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let effective_hint = fallback_title_for(&opts.path, opts.title_hint.as_deref());
    let mut parsed = if kind == "ppt" {
        pptx::parse_pptx(
            converted_path,
            opts.render_slides,
            opts.slides_out_dir.as_deref(),
            opts.images_out_dir.as_deref(),
            Some(&effective_hint),
            on_progress,
        )?
    } else {
        docx::parse_docx(
            converted_path,
            opts.images_out_dir.as_deref(),
            Some(&effective_hint),
            on_progress,
        )?
    };

    if kind == "ppt"
        && let Some(root) = opts.images_out_dir.as_deref()
    {
        let mut manifest = crate::sidecar::read_source_manifest(root)?;
        for page in &mut manifest.pages {
            page.warnings.push("converted_ppt".into());
        }
        manifest.write(root)?;
    }
    parsed.kind = kind.to_string();
    parsed
        .warnings
        .push(format!("converted_from_legacy_{kind}"));
    Ok(parsed)
}
