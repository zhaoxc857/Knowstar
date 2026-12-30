use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::settings::{AppSettings, normalize_optional_path};

use super::ExportToolsStatus;

const CJK_FONT_FAMILIES: &[&str] = &[
    "Noto Sans SC",
    "Noto Serif SC",
    "PingFang SC",
    "Hiragino Sans GB",
    "Microsoft YaHei",
    "SimSun",
    "SimHei",
    "DengXian",
    "Source Han Sans",
    "Source Han Serif",
    "WenQuanYi",
];

#[derive(Debug, Clone)]
pub struct ToolResolution {
    pub path: PathBuf,
    pub version: Option<String>,
}

pub fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

pub fn current_target_triple() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "aarch64-pc-windows-msvc"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else {
        "x86_64-unknown-linux-gnu"
    }
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

const MAX_FONT_SCAN_DEPTH: usize = 4;
const WIN_X64_PANDOC_FALLBACK: &str = "pandoc-x86_64-pc-windows-msvc.exe";

fn runtime_bundled_candidates_for_target(
    tool_name: &str,
    resource_dir: Option<&Path>,
    triple: &str,
    ext: &str,
    is_windows_arm64: bool,
) -> Vec<PathBuf> {
    let suffixed = format!("{tool_name}-{triple}{ext}");
    let plain = format!("{tool_name}{ext}");
    let arm64_pandoc_fallback = is_windows_arm64 && tool_name == "pandoc";

    let mut out = Vec::new();
    if let Some(res_dir) = resource_dir {
        out.push(res_dir.join("binaries").join(&suffixed));
        if arm64_pandoc_fallback {
            out.push(res_dir.join("binaries").join(WIN_X64_PANDOC_FALLBACK));
        }
        out.push(res_dir.join("binaries").join(&plain));
        out.push(res_dir.join(&suffixed));
        if arm64_pandoc_fallback {
            out.push(res_dir.join(WIN_X64_PANDOC_FALLBACK));
        }
        out.push(res_dir.join(&plain));
    }

    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        out.push(exe_dir.join("binaries").join(&suffixed));
        if arm64_pandoc_fallback {
            out.push(exe_dir.join("binaries").join(WIN_X64_PANDOC_FALLBACK));
        }
        out.push(exe_dir.join("binaries").join(&plain));
        out.push(exe_dir.join(&suffixed));
        if arm64_pandoc_fallback {
            out.push(exe_dir.join(WIN_X64_PANDOC_FALLBACK));
        }
        out.push(exe_dir.join(&plain));
    }

    out
}

fn dev_manifest_candidates_for_target(
    tool_name: &str,
    triple: &str,
    ext: &str,
    is_windows_arm64: bool,
) -> Vec<PathBuf> {
    #[cfg(any(debug_assertions, test))]
    {
        let suffixed = format!("{tool_name}-{triple}{ext}");
        let plain = format!("{tool_name}{ext}");
        let arm64_pandoc_fallback = is_windows_arm64 && tool_name == "pandoc";
        let dev_bins = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
        let mut out = vec![dev_bins.join(suffixed)];
        if arm64_pandoc_fallback {
            out.push(dev_bins.join(WIN_X64_PANDOC_FALLBACK));
        }
        out.push(dev_bins.join(plain));
        out
    }
    #[cfg(not(any(debug_assertions, test)))]
    {
        let _ = (tool_name, triple, ext, is_windows_arm64);
        Vec::new()
    }
}

#[cfg(test)]
fn bundled_candidates_for_target(
    tool_name: &str,
    resource_dir: Option<&Path>,
    triple: &str,
    ext: &str,
    is_windows_arm64: bool,
) -> Vec<PathBuf> {
    let mut out = runtime_bundled_candidates_for_target(
        tool_name,
        resource_dir,
        triple,
        ext,
        is_windows_arm64,
    );
    out.extend(dev_manifest_candidates_for_target(
        tool_name,
        triple,
        ext,
        is_windows_arm64,
    ));
    out
}

fn app_data_candidates_for_target(
    tool_name: &str,
    data_dir: Option<&Path>,
    triple: &str,
    ext: &str,
    is_windows_arm64: bool,
) -> Vec<PathBuf> {
    let Some(base_data_dir) = data_dir else {
        return Vec::new();
    };
    let bin_dir = base_data_dir.join("binaries");
    let suffixed = format!("{tool_name}-{triple}{ext}");
    let plain = format!("{tool_name}{ext}");

    let mut out = vec![bin_dir.join(suffixed)];
    if is_windows_arm64 && tool_name == "pandoc" {
        out.push(bin_dir.join(WIN_X64_PANDOC_FALLBACK));
    }
    out.push(bin_dir.join(plain));
    out
}

pub fn app_data_candidates(tool_name: &str, data_dir: Option<&Path>) -> Vec<PathBuf> {
    app_data_candidates_for_target(
        tool_name,
        data_dir,
        current_target_triple(),
        exe_suffix(),
        cfg!(all(target_os = "windows", target_arch = "aarch64")),
    )
}

fn os_fallback_candidates(tool_name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();

    #[cfg(windows)]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let user_profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
        if tool_name == "pandoc" {
            if let Some(ref lad) = local_app_data {
                out.push(lad.join("Pandoc").join("pandoc.exe"));
            }
            out.push(PathBuf::from(r"C:\Program Files\Pandoc\pandoc.exe"));
        } else if tool_name == "typst" {
            if let Some(ref lad) = local_app_data {
                out.push(lad.join("Programs").join("typst").join("typst.exe"));
            }
            if let Some(ref home) = user_profile {
                out.push(home.join(".cargo").join("bin").join("typst.exe"));
            }
        }
    }

    #[cfg(not(windows))]
    {
        out.push(PathBuf::from("/opt/homebrew/bin").join(tool_name));
        out.push(PathBuf::from("/usr/local/bin").join(tool_name));
        out.push(PathBuf::from("/usr/bin").join(tool_name));
    }

    out
}

// Never resolve a compiler from a relative PATH entry or from the document.
pub(super) fn resolve_xelatex() -> Option<PathBuf> {
    let file = format!("xelatex{}", exe_suffix());
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
}

fn find_in_path(tool_name: &str) -> Option<PathBuf> {
    let file_name = format!("{tool_name}{}", exe_suffix());
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn resolve_tool_path_with_data_dir(
    tool_name: &str,
    override_path: Option<&str>,
    resource_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> AppResult<PathBuf> {
    let triple = current_target_triple();
    let ext = exe_suffix();
    let is_windows_arm64 = cfg!(all(target_os = "windows", target_arch = "aarch64"));

    // 1. Strict override semantics: when user configures a custom path, NEVER fall back.
    if let Some(custom) = normalize_optional_path(override_path) {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Ok(p);
        }
        return Err(AppError::export_tool_missing(tool_name));
    }

    // 2. Bundled release resources (`resource_dir/binaries/...` and `exe_dir/binaries/...`).
    for candidate in runtime_bundled_candidates_for_target(
        tool_name,
        resource_dir,
        triple,
        ext,
        is_windows_arm64,
    ) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    // 3. On-demand downloaded binaries in `{data_dir}/binaries/...`.
    for candidate in app_data_candidates_for_target(
        tool_name,
        data_dir,
        triple,
        ext,
        is_windows_arm64,
    ) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    // 4. Local workspace `src-tauri/binaries/...` (debug/test builds only).
    for candidate in dev_manifest_candidates_for_target(tool_name, triple, ext, is_windows_arm64) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    // 5. System PATH + OS well-known installation paths.
    if let Some(found) = find_in_path(tool_name) {
        return Ok(found);
    }

    for candidate in os_fallback_candidates(tool_name) {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(AppError::export_tool_missing(tool_name))
}

pub fn resolve_pandoc(settings: &AppSettings, resource_dir: Option<&Path>) -> AppResult<PathBuf> {
    resolve_pandoc_with_data_dir(settings, resource_dir, None)
}

pub fn resolve_pandoc_with_data_dir(
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> AppResult<PathBuf> {
    resolve_tool_path_with_data_dir(
        "pandoc",
        settings.pandoc_path.as_deref(),
        resource_dir,
        data_dir,
    )
}

pub fn resolve_typst(settings: &AppSettings, resource_dir: Option<&Path>) -> AppResult<PathBuf> {
    resolve_typst_with_data_dir(settings, resource_dir, None)
}

pub fn resolve_typst_with_data_dir(
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> AppResult<PathBuf> {
    resolve_tool_path_with_data_dir(
        "typst",
        settings.typst_path.as_deref(),
        resource_dir,
        data_dir,
    )
}

pub async fn probe_version(path: &Path) -> Option<String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version");
    apply_no_window(&mut cmd);
    cmd.kill_on_drop(true);

    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

pub fn bundled_font_dirs(resource_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(res_dir) = resource_dir {
        let p = res_dir.join("fonts");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    #[cfg(any(debug_assertions, test))]
    {
        let dev_fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join("fonts");
        if dev_fonts.is_dir() {
            dirs.push(dev_fonts);
        }
    }
    dirs
}

fn match_cjk_families(text: &str, found: &mut BTreeSet<String>) {
    let lower = text.to_ascii_lowercase();
    for &family in CJK_FONT_FAMILIES {
        if lower.contains(&family.to_ascii_lowercase()) {
            found.insert(family.to_string());
        }
    }
}

fn scan_font_dir_files(dir: &Path, found: &mut BTreeSet<String>) {
    scan_font_dir_files_bounded(dir, 0, MAX_FONT_SCAN_DEPTH, found);
}

fn scan_font_dir_files_bounded(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    found: &mut BTreeSet<String>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    const PATTERNS: &[(&str, &str)] = &[
        ("notosanssc", "Noto Sans SC"),
        ("notoserifsc", "Noto Serif SC"),
        ("notosanscjk", "Noto Sans SC"),
        ("notoserifcjk", "Noto Serif SC"),
        ("noto sans cjk", "Noto Sans SC"),
        ("noto serif cjk", "Noto Serif SC"),
        ("sourcehansans", "Source Han Sans"),
        ("sourcehanserif", "Source Han Serif"),
        ("msyh", "Microsoft YaHei"),
        ("simsun", "SimSun"),
        ("simhei", "SimHei"),
        ("deng", "DengXian"),
        ("pingfang", "PingFang SC"),
        ("hiragino", "Hiragino Sans GB"),
        ("wqy", "WenQuanYi"),
    ];
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth < max_depth {
                scan_font_dir_files_bounded(&entry.path(), depth + 1, max_depth, found);
            }
            continue;
        }
        if !(file_type.is_file() || (file_type.is_symlink() && entry.path().is_file())) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !(name.ends_with(".ttf")
            || name.ends_with(".otf")
            || name.ends_with(".ttc")
            || name.ends_with(".otc"))
        {
            continue;
        }
        for &(pat, label) in PATTERNS {
            if name.contains(pat) {
                found.insert(label.to_string());
            }
        }
    }
}

pub async fn detect_cjk_fonts(
    typst_path: Option<&Path>,
    resource_dir: Option<&Path>,
) -> Vec<String> {
    let mut found = BTreeSet::new();

    for dir in bundled_font_dirs(resource_dir) {
        scan_font_dir_files(&dir, &mut found);
    }

    if let Some(typst) = typst_path {
        let mut cmd = Command::new(typst);
        cmd.arg("fonts");
        for dir in bundled_font_dirs(resource_dir) {
            cmd.arg("--font-path").arg(dir);
        }
        apply_no_window(&mut cmd);
        cmd.kill_on_drop(true);
        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), cmd.output()).await
            && out.status.success()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                match_cjk_families(line, &mut found);
            }
        }
    }

    if found.is_empty() {
        let mut os_dirs = Vec::new();
        #[cfg(windows)]
        {
            os_dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
            if let Some(lad) = std::env::var_os("LOCALAPPDATA") {
                os_dirs.push(PathBuf::from(lad).join("Microsoft").join("Windows").join("Fonts"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            os_dirs.push(PathBuf::from("/System/Library/Fonts"));
            os_dirs.push(PathBuf::from("/Library/Fonts"));
            if let Some(home) = std::env::var_os("HOME") {
                os_dirs.push(PathBuf::from(home).join("Library").join("Fonts"));
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            os_dirs.push(PathBuf::from("/usr/share/fonts"));
            os_dirs.push(PathBuf::from("/usr/local/share/fonts"));
            if let Some(home) = std::env::var_os("HOME") {
                os_dirs.push(PathBuf::from(home).join(".local/share/fonts"));
            }
        }

        for dir in os_dirs {
            scan_font_dir_files(&dir, &mut found);
        }
    }

    found.into_iter().collect()
}

pub async fn check_tools(
    settings: &AppSettings,
    resource_dir: Option<&Path>,
) -> ExportToolsStatus {
    check_tools_with_data_dir(settings, resource_dir, None).await
}

pub async fn check_tools_with_data_dir(
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    data_dir: Option<&Path>,
) -> ExportToolsStatus {
    let pandoc_path = resolve_pandoc_with_data_dir(settings, resource_dir, data_dir).ok();
    let typst_path = resolve_typst_with_data_dir(settings, resource_dir, data_dir).ok();
    let xelatex_path = resolve_xelatex();

    let pandoc_probe = async {
        match pandoc_path {
            Some(path) => {
                let version = probe_version(&path).await;
                Some(ToolResolution { path, version })
            }
            None => None,
        }
    };
    let typst_probe = async {
        match typst_path.as_deref() {
            Some(path) => {
                let version = probe_version(path).await;
                Some(ToolResolution {
                    path: path.to_path_buf(),
                    version,
                })
            }
            None => None,
        }
    };
    let fonts_probe = detect_cjk_fonts(typst_path.as_deref(), resource_dir);

    let xelatex_probe = async {
        match xelatex_path.as_deref() {
            Some(path) => probe_version(path).await.is_some_and(|name| name.contains("XeTeX")),
            None => false,
        }
    };
    let (pandoc_res, typst_res, cjk_fonts, xelatex_available) =
        tokio::join!(pandoc_probe, typst_probe, fonts_probe, xelatex_probe);

    ExportToolsStatus {
        pandoc_available: pandoc_res.as_ref().is_some_and(|r| r.version.is_some()),
        pandoc_path: pandoc_res.as_ref().map(|r| r.path.to_string_lossy().into_owned()),
        pandoc_version: pandoc_res.and_then(|r| r.version),
        xelatex_available,
        xelatex_path: xelatex_path.map(|p| p.to_string_lossy().into_owned()),
        typst_available: typst_res.as_ref().is_some_and(|r| r.version.is_some()),
        typst_path: typst_res.as_ref().map(|r| r.path.to_string_lossy().into_owned()),
        typst_version: typst_res.and_then(|r| r.version),
        fonts_available: !cjk_fonts.is_empty(),
        cjk_fonts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_respects_missing_override_without_path_fallback() {
        let missing = PathBuf::from("/nonexistent-knowstar-bin-dir/pandoc-missing-xyz");
        let settings = AppSettings {
            pandoc_path: Some(missing.to_string_lossy().into_owned()),
            typst_path: Some("/nonexistent-knowstar-bin-dir/typst-missing-xyz".to_string()),
            ..AppSettings::default()
        };

        let status = check_tools(&settings, None).await;
        assert!(!status.pandoc_available);
        assert_eq!(status.pandoc_path, None);
        assert!(!status.typst_available);
        assert_eq!(status.typst_path, None);

        let err_pandoc = resolve_pandoc(&settings, None).unwrap_err();
        assert_eq!(err_pandoc.code, "export_tool_missing");
        let err_typst = resolve_typst(&settings, None).unwrap_err();
        assert_eq!(err_typst.code, "export_tool_missing");
    }

    #[test]
    fn discovery_treats_whitespace_override_as_unset() {
        assert_eq!(normalize_optional_path(Some("   \t\n ")), None);
        assert_eq!(
            normalize_optional_path(Some("  /usr/bin/pandoc  ")),
            Some("/usr/bin/pandoc".to_string())
        );
    }

    #[test]
    fn windows_arm64_bundled_candidates_include_x86_64_pandoc_fallback_and_recursive_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let res_dir = dir.path().join("resources");
        let cands = bundled_candidates_for_target(
            "pandoc",
            Some(&res_dir),
            "aarch64-pc-windows-msvc",
            ".exe",
            true,
        );
        assert!(
            cands.contains(&res_dir.join("binaries").join("pandoc-x86_64-pc-windows-msvc.exe")),
            "expected resource_dir/binaries/pandoc-x86_64-pc-windows-msvc.exe in {cands:?}"
        );
        assert!(
            cands.contains(&res_dir.join("pandoc-x86_64-pc-windows-msvc.exe")),
            "expected resource_dir/pandoc-x86_64-pc-windows-msvc.exe in {cands:?}"
        );

        let typst_cands = bundled_candidates_for_target(
            "typst",
            Some(&res_dir),
            "aarch64-pc-windows-msvc",
            ".exe",
            true,
        );
        assert!(
            !typst_cands
                .iter()
                .any(|p| p.to_string_lossy().contains("pandoc-x86_64")),
            "typst candidates must not include pandoc fallback"
        );

        // Bounded recursive font scan finds depth <= 4 subdirectories and stops beyond max_depth
        let nested_ok = dir.path().join("fonts/truetype/noto");
        std::fs::create_dir_all(&nested_ok).unwrap();
        std::fs::write(nested_ok.join("NotoSansCJK-Regular.ttc"), b"dummy").unwrap();

        let too_deep = dir.path().join("fonts/a/b/c/d/e/f");
        std::fs::create_dir_all(&too_deep).unwrap();
        std::fs::write(too_deep.join("wqy-zenhei.ttc"), b"dummy").unwrap();

        let mut found = BTreeSet::new();
        scan_font_dir_files(&dir.path().join("fonts"), &mut found);
        assert!(found.contains("Noto Sans SC"));
        assert!(!found.contains("WenQuanYi"));
    }

    #[tokio::test]
    async fn discovery_priority_orders_override_then_bundled_then_app_data_and_keeps_strict_override_error() {
        let dir = tempfile::tempdir().unwrap();
        let res_dir = dir.path().join("resources");
        let data_dir = dir.path().join("app_data");
        let custom_dir = dir.path().join("custom");
        std::fs::create_dir_all(res_dir.join("binaries")).unwrap();
        std::fs::create_dir_all(data_dir.join("binaries")).unwrap();
        std::fs::create_dir_all(&custom_dir).unwrap();

        let triple = current_target_triple();
        let ext = exe_suffix();
        let pandoc_filename = format!("pandoc-{triple}{ext}");
        let typst_filename = format!("typst-{triple}{ext}");

        let data_pandoc = data_dir.join("binaries").join(&pandoc_filename);
        let data_typst = data_dir.join("binaries").join(&typst_filename);
        std::fs::write(&data_pandoc, b"app-data-pandoc").unwrap();
        std::fs::write(&data_typst, b"app-data-typst").unwrap();

        // 1. When bundled `resource_dir` is empty, `{data_dir}/binaries` wins over dev/PATH!
        let default_settings = AppSettings::default();
        assert_eq!(
            resolve_pandoc_with_data_dir(&default_settings, Some(&res_dir), Some(&data_dir))
                .unwrap(),
            data_pandoc
        );
        assert_eq!(
            resolve_typst_with_data_dir(&default_settings, Some(&res_dir), Some(&data_dir))
                .unwrap(),
            data_typst
        );

        let status =
            check_tools_with_data_dir(&default_settings, Some(&res_dir), Some(&data_dir)).await;
        // Discovery preserves the path for diagnostics, but neither file can run --version.
        assert!(!status.pandoc_available);
        assert!(status.pandoc_version.is_none());
        assert_eq!(
            status.pandoc_path.as_deref(),
            Some(data_pandoc.to_string_lossy().as_ref())
        );
        assert!(!status.typst_available);
        assert!(status.typst_version.is_none());
        assert_eq!(
            status.typst_path.as_deref(),
            Some(data_typst.to_string_lossy().as_ref())
        );

        // 2. When bundled `resource_dir/binaries/` also has the binary, bundled wins over `data_dir`!
        let bundled_pandoc = res_dir.join("binaries").join(&pandoc_filename);
        std::fs::write(&bundled_pandoc, b"bundled-pandoc").unwrap();
        assert_eq!(
            resolve_pandoc_with_data_dir(&default_settings, Some(&res_dir), Some(&data_dir))
                .unwrap(),
            bundled_pandoc
        );

        // 3. Valid custom override wins over BOTH bundled and `data_dir`!
        let custom_pandoc = custom_dir.join(format!("my-pandoc{ext}"));
        std::fs::write(&custom_pandoc, b"custom-pandoc").unwrap();
        let valid_override = AppSettings {
            pandoc_path: Some(custom_pandoc.to_string_lossy().into_owned()),
            ..AppSettings::default()
        };
        assert_eq!(
            resolve_pandoc_with_data_dir(&valid_override, Some(&res_dir), Some(&data_dir)).unwrap(),
            custom_pandoc
        );

        // 4. Missing custom override MUST strictly error without falling back to bundled or `data_dir`!
        let missing_override = AppSettings {
            pandoc_path: Some(
                custom_dir
                    .join("nonexistent-pandoc")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..AppSettings::default()
        };
        let err =
            resolve_pandoc_with_data_dir(&missing_override, Some(&res_dir), Some(&data_dir))
                .unwrap_err();
        assert_eq!(err.code, "export_tool_missing");

        // 5. Windows ARM64 `app_data_candidates` includes x86_64 pandoc emulation fallback.
        let arm64_cands = app_data_candidates_for_target(
            "pandoc",
            Some(&data_dir),
            "aarch64-pc-windows-msvc",
            ".exe",
            true,
        );
        assert!(
            arm64_cands.contains(
                &data_dir
                    .join("binaries")
                    .join("pandoc-x86_64-pc-windows-msvc.exe")
            )
        );
    }
}
