//! Architectural isolation boundary tests enforcing strict domain independence
//! between Research (`src/research/`, `src/tools/research_tools.rs`,
//! `src/skills/research_registry.rs`, `src/commands/research.rs`) and Learning
//! (`src/learning/`, `src/tutor/`, `src/tools/learning_tools.rs`).

use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read directory {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn scan_forbidden_patterns(
    files: &[PathBuf],
    src_root: &Path,
    forbidden: &[&str],
) -> Vec<String> {
    let mut violations = Vec::new();
    for path in files {
        let content = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let rel = path.strip_prefix(src_root).unwrap_or(path);
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            for &pat in forbidden {
                if line.contains(pat) {
                    violations.push(format!("{}:{}: forbidden reference `{pat}` -> {trimmed}", rel.display(), idx + 1));
                }
            }
        }
    }
    violations
}

#[test]
fn research_and_learning_domains_have_zero_cross_imports() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");

    let mut research_files = Vec::new();
    collect_rs_files(&src_root.join("research"), &mut research_files);
    research_files.push(src_root.join("tools").join("research_tools.rs"));
    research_files.push(src_root.join("skills").join("research_registry.rs"));
    research_files.push(src_root.join("commands").join("research.rs"));
    research_files.sort();

    let mut learning_files = Vec::new();
    collect_rs_files(&src_root.join("learning"), &mut learning_files);
    collect_rs_files(&src_root.join("tutor"), &mut learning_files);
    learning_files.push(src_root.join("tools").join("learning_tools.rs"));
    learning_files.sort();

    assert!(
        !research_files.is_empty(),
        "expected Research domain files under src/research/"
    );
    assert!(
        !learning_files.is_empty(),
        "expected Learning domain files under src/learning/ and src/tutor/"
    );

    let research_violations = scan_forbidden_patterns(
        &research_files,
        &src_root,
        &[
            "crate::learning",
            "crate::tutor",
            "crate::tools::learning_tools",
        ],
    );
    assert!(
        research_violations.is_empty(),
        "Research domain must NEVER import Learning/Tutor modules:\n{}",
        research_violations.join("\n")
    );

    let learning_violations = scan_forbidden_patterns(
        &learning_files,
        &src_root,
        &[
            "crate::research",
            "crate::tools::research_tools",
            "crate::skills::research_registry",
            "crate::commands::research",
        ],
    );
    assert!(
        learning_violations.is_empty(),
        "Learning/Tutor domain must NEVER import Research modules:\n{}",
        learning_violations.join("\n")
    );
}
