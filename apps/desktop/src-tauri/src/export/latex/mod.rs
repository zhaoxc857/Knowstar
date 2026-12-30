//! Optional XeLaTeX PDF backend. Pandoc only parses Markdown to a data tree.
//! Compile a private document assembled from our template and escaped text.
mod math;
mod render;
mod table;

pub(super) use math::{group_math_primes, has_primed_index, map_notation, permitted, primed_signal};

use super::{discovery::apply_no_window, preprocess::CollectedAsset};
use std::{collections::HashMap, fs, path::Path, process::Stdio, time::Duration};
use tokio::process::Command;

const READER: &str = "markdown-citations-yaml_metadata_block-raw_attribute-raw_tex-raw_html-latex_macros-implicit_figures-smart+tex_math_dollars+pipe_tables+strikeout+task_lists+fenced_divs+bracketed_spans";

fn pictures(dir: &Path, assets: &[&CollectedAsset]) -> Option<HashMap<String, String>> {
    let mut map = HashMap::new();
    for (index, asset) in assets.iter().enumerate() {
        let key = &asset.archive_rel_path;
        let name = key.strip_prefix("assets/")?;
        if !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return None;
        }
        let (_, ext) = name.rsplit_once('.')?;
        let ext = match ext.to_ascii_lowercase().as_str() {
            "png" => "png",
            "jpg" | "jpeg" => "jpg",
            // Typst supports additional validated formats such as SVG.
            _ => return None,
        };
        let alias = format!("fig{index}.{ext}");
        let src = dir.join(key);
        let dst = dir.join(&alias);
        fs::hard_link(&src, &dst)
            .or_else(|_| fs::copy(&src, &dst).map(|_| ()))
            .ok()?;
        map.insert(key.clone(), alias);
    }
    Some(map)
}

async fn run(cmd: &mut Command, dir: &Path, seconds: u64) -> Option<()> {
    apply_no_window(cmd);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(seconds), cmd.status())
        .await
        .ok()?
        .ok()?
        .success()
        .then_some(())
}

// Never copy a partial PDF to the selected destination. An unsupported input,
// missing package, missing glyph or compiler failure routes to the existing PDF backend.
pub(super) async fn compile(
    dir: &Path,
    pandoc: &Path,
    engine: &Path,
    title: &str,
    assets: &[&CollectedAsset],
) -> Option<()> {
    let images = pictures(dir, assets)?;
    let mut parser = Command::new(pandoc);
    parser.args([
        "--sandbox",
        "--from",
        READER,
        "--to=json",
        "--output=book.json",
        "input.md",
    ]);
    run(&mut parser, dir, 120).await?;
    let path = dir.join("book.json");
    if fs::metadata(&path).ok()?.len() > 64 * 1024 * 1024 {
        return None;
    }
    let tex = {
        let doc = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        render::book(&doc, title, &images)?
    };
    fs::write(dir.join("book.tex"), tex).ok()?;
    let mut compiler = Command::new(engine);
    compiler
        .env("openin_any", "p")
        .env("openout_any", "p")
        .env("shell_escape", "f")
        .args([
            "-no-shell-escape",
            "-halt-on-error",
            "-interaction=nonstopmode",
            "-file-line-error",
        ]);
    if engine
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("miktex")
    {
        compiler.arg("--disable-installer");
    }
    compiler.arg("book.tex");
    run(&mut compiler, dir, 240).await?;
    let log = dir.join("book.log");
    if fs::metadata(&log).ok()?.len() > 16 * 1024 * 1024 {
        return None;
    }
    let diagnostics = fs::read(log).ok()?;
    if String::from_utf8_lossy(&diagnostics).contains("Missing character:") {
        return None;
    }
    let file = dir.join("book.pdf");
    let mut header = [0u8; 5];
    use std::io::Read;
    fs::File::open(file).ok()?.read_exact(&mut header).ok()?;
    (header == *b"%PDF-").then_some(())
}
