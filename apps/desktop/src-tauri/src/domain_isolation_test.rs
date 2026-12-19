//! Architectural isolation boundary tests enforcing strict bidirectional domain
//! independence between Research (`src/research/**`, `src/tools/research_tools.rs`,
//! `src/skills/research_registry.rs`, `src/commands/research.rs`) and Learning
//! (`src/learning/**`, `src/tutor/**`, `src/commands/learning.rs`,
//! `src/tools/learning_tools.rs`, `src/skills/registry.rs`).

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

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Strips Rust line comments (`// ...`) and nested block comments (`/* ... */`)
/// while preserving exact newline positions (`\n`). When `blank_string_literals`
/// is true, string, raw-string, byte-string, and char literal payloads are replaced
/// with spaces so prose strings never cause false-positive identifier matches.
fn sanitize_rust_source(src: &str, blank_string_literals: bool) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = Vec::with_capacity(len);
    let mut i = 0;

    while i < len {
        let b = bytes[i];

        // Line comment `//...`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let mut depth = 1usize;
            i += 2;
            while i < len && depth > 0 {
                if bytes[i] == b'\n' {
                    out.push(b'\n');
                    i += 1;
                } else if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    out.push(b' ');
                    i += 1;
                }
            }
            continue;
        }

        // Raw string literal `r#"..."#` or `br#"..."#`
        if (b == b'r' || (b == b'b' && i + 1 < len && bytes[i + 1] == b'r')) && {
            let start_r = if b == b'b' { i + 1 } else { i };
            let mut j = start_r + 1;
            while j < len && bytes[j] == b'#' {
                j += 1;
            }
            j < len && bytes[j] == b'"'
        } {
            let start_r = if b == b'b' {
                out.push(if blank_string_literals { b' ' } else { b'b' });
                i + 1
            } else {
                i
            };
            out.push(if blank_string_literals { b' ' } else { b'r' });
            let mut hashes = 0usize;
            let mut j = start_r + 1;
            while j < len && bytes[j] == b'#' {
                hashes += 1;
                out.push(if blank_string_literals { b' ' } else { b'#' });
                j += 1;
            }
            // Opening quote
            out.push(b'"');
            i = j + 1;
            while i < len {
                if bytes[i] == b'"'
                    && i + 1 + hashes <= len
                    && bytes[i + 1..i + 1 + hashes].iter().all(|&c| c == b'#')
                {
                    out.push(b'"');
                    for _ in 0..hashes {
                        out.push(if blank_string_literals { b' ' } else { b'#' });
                    }
                    i += 1 + hashes;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push(b'\n');
                } else if blank_string_literals {
                    out.push(b' ');
                } else {
                    out.push(bytes[i]);
                }
                i += 1;
            }
            continue;
        }

        // Char literal `'c'` or `'\x'` (must NOT treat `'"'` as opening a string!)
        if b == b'\'' {
            if i + 2 < len && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\'' {
                out.push(b'\'');
                out.push(if blank_string_literals { b' ' } else { bytes[i + 1] });
                out.push(b'\'');
                i += 3;
                continue;
            }
            if i + 3 < len && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
                out.push(b'\'');
                out.push(b' ');
                out.push(b' ');
                out.push(b'\'');
                i += 4;
                continue;
            }
        }

        // Standard string literal `"..."` or `b"..."`
        if b == b'"' || (b == b'b' && i + 1 < len && bytes[i + 1] == b'"') {
            if b == b'b' {
                out.push(if blank_string_literals { b' ' } else { b'b' });
                i += 1;
            }
            out.push(b'"');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    if blank_string_literals {
                        out.push(b' ');
                        if bytes[i + 1] == b'\n' {
                            out.push(b'\n');
                        } else {
                            out.push(b' ');
                        }
                    } else {
                        out.push(bytes[i]);
                        out.push(bytes[i + 1]);
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    out.push(b'"');
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push(b'\n');
                } else if blank_string_literals {
                    out.push(b' ');
                } else {
                    out.push(bytes[i]);
                }
                i += 1;
            }
            continue;
        }

        out.push(b);
        i += 1;
    }

    String::from_utf8(out).expect("sanitized Rust source must remain valid UTF-8")
}

/// Checks whether non-comment Rust source contains `pattern` as a standalone
/// identifier/module path (for Rust module paths like `super::research_tools` or
/// `research::`) or as a path literal (when `pattern` contains `/`, such as
/// `"skills/research/"` inside `include_str!`).
fn contains_ident_path(src: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    if pattern.contains('/') {
        let no_comments = sanitize_rust_source(src, false);
        return no_comments.contains(pattern);
    }

    let code = sanitize_rust_source(src, true);
    let hay = code.as_bytes();
    let needle = pattern.as_bytes();
    if needle.len() > hay.len() {
        return false;
    }

    let check_start_boundary = is_ident_byte(needle[0]);
    let check_end_boundary = is_ident_byte(needle[needle.len() - 1]);

    let mut search_from = 0usize;
    while let Some(rel_pos) = code[search_from..].find(pattern) {
        let start = search_from + rel_pos;
        let end = start + needle.len();

        let prev_ok = if check_start_boundary && start > 0 {
            !is_ident_byte(hay[start - 1])
        } else {
            true
        };
        let next_ok = if check_end_boundary && end < hay.len() {
            !is_ident_byte(hay[end])
        } else {
            true
        };

        if prev_ok && next_ok {
            return true;
        }
        search_from = start + 1;
    }
    false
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
        if !forbidden.iter().any(|pat| contains_ident_path(&content, pat)) {
            continue;
        }

        let rel = path.strip_prefix(src_root).unwrap_or(path);
        let code_lines: Vec<&str> = content.lines().collect();
        let sanitized_ident = sanitize_rust_source(&content, true);
        let sanitized_lit = sanitize_rust_source(&content, false);
        let ident_lines: Vec<&str> = sanitized_ident.lines().collect();
        let lit_lines: Vec<&str> = sanitized_lit.lines().collect();

        for &pat in forbidden {
            let lines_to_check = if pat.contains('/') {
                &lit_lines
            } else {
                &ident_lines
            };
            let mut matched_line = false;
            for (idx, line) in lines_to_check.iter().enumerate() {
                let hit = if pat.contains('/') {
                    line.contains(pat)
                } else {
                    contains_ident_path(line, pat)
                };
                if hit {
                    matched_line = true;
                    let orig = code_lines.get(idx).map(|s| s.trim()).unwrap_or("");
                    violations.push(format!(
                        "{}:{}: forbidden reference `{pat}` -> {orig}",
                        rel.display(),
                        idx + 1
                    ));
                }
            }
            if !matched_line && contains_ident_path(&content, pat) {
                violations.push(format!(
                    "{}: forbidden multiline reference `{pat}`",
                    rel.display()
                ));
            }
        }
    }
    violations
}

#[test]
fn research_and_learning_domains_have_zero_cross_imports() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");

    // 1. src/learning/** (+ src/tutor/**) -> zero references to Research domain
    let mut learning_dir_files = Vec::new();
    collect_rs_files(&src_root.join("learning"), &mut learning_dir_files);
    collect_rs_files(&src_root.join("tutor"), &mut learning_dir_files);
    learning_dir_files.sort();
    assert!(
        !learning_dir_files.is_empty(),
        "expected Learning/Tutor domain files under src/learning/ and src/tutor/"
    );
    let learning_dir_violations = scan_forbidden_patterns(
        &learning_dir_files,
        &src_root,
        &[
            "crate::research",
            "research::",
            "super::research",
            "research_tools",
            "research_registry",
            "commands::research",
        ],
    );
    assert!(
        learning_dir_violations.is_empty(),
        "src/learning/** and src/tutor/** must NEVER reference Research modules:\n{}",
        learning_dir_violations.join("\n")
    );

    // 2. src/research/** (+ commands/research.rs & skills/research_registry.rs) -> zero references to Learning domain
    let mut research_dir_files = Vec::new();
    collect_rs_files(&src_root.join("research"), &mut research_dir_files);
    research_dir_files.push(src_root.join("commands").join("research.rs"));
    research_dir_files.push(src_root.join("skills").join("research_registry.rs"));
    research_dir_files.sort();
    assert!(
        !research_dir_files.is_empty(),
        "expected Research domain files under src/research/"
    );
    let research_dir_violations = scan_forbidden_patterns(
        &research_dir_files,
        &src_root,
        &[
            "crate::learning",
            "learning::",
            "super::learning",
            "learning_tools",
            "commands::learning",
            "crate::tutor",
        ],
    );
    assert!(
        research_dir_violations.is_empty(),
        "src/research/** must NEVER reference Learning modules:\n{}",
        research_dir_violations.join("\n")
    );

    // 3. src/commands/learning.rs -> zero references to Research domain
    let commands_learning = vec![src_root.join("commands").join("learning.rs")];
    let commands_learning_violations = scan_forbidden_patterns(
        &commands_learning,
        &src_root,
        &[
            "crate::research",
            "research::",
            "super::research",
            "commands::research",
            "research_tools",
            "research_registry",
        ],
    );
    assert!(
        commands_learning_violations.is_empty(),
        "src/commands/learning.rs must NEVER reference Research modules:\n{}",
        commands_learning_violations.join("\n")
    );

    // 4. src/tools/learning_tools.rs -> forbid super::research_tools and all Research modules
    let tools_learning = vec![src_root.join("tools").join("learning_tools.rs")];
    let tools_learning_violations = scan_forbidden_patterns(
        &tools_learning,
        &src_root,
        &[
            "super::research_tools",
            "crate::tools::research_tools",
            "research_tools",
            "crate::research",
            "research::",
            "commands::research",
            "research_registry",
        ],
    );
    assert!(
        tools_learning_violations.is_empty(),
        "src/tools/learning_tools.rs must NEVER reference Research tools/modules:\n{}",
        tools_learning_violations.join("\n")
    );

    // 5. src/tools/research_tools.rs -> forbid super::learning_tools and all Learning modules
    let tools_research = vec![src_root.join("tools").join("research_tools.rs")];
    let tools_research_violations = scan_forbidden_patterns(
        &tools_research,
        &src_root,
        &[
            "super::learning_tools",
            "crate::tools::learning_tools",
            "learning_tools",
            "crate::learning",
            "learning::",
            "commands::learning",
            "crate::tutor",
        ],
    );
    assert!(
        tools_research_violations.is_empty(),
        "src/tools/research_tools.rs must NEVER reference Learning tools/modules:\n{}",
        tools_research_violations.join("\n")
    );

    // 6. src/skills/registry.rs -> forbid Research modules and skills/research/ assets
    let skills_registry = vec![src_root.join("skills").join("registry.rs")];
    let skills_registry_violations = scan_forbidden_patterns(
        &skills_registry,
        &src_root,
        &[
            "crate::research",
            "research::",
            "research_registry",
            "skills/research/",
        ],
    );
    assert!(
        skills_registry_violations.is_empty(),
        "src/skills/registry.rs must NEVER embed or reference Research skills/modules:\n{}",
        skills_registry_violations.join("\n")
    );
}

#[test]
fn contains_ident_path_catches_relative_and_crate_imports_while_ignoring_comments() {
    // Must detect relative `super::` and `crate::` cross-domain imports
    assert!(contains_ident_path(
        "use super::research_tools::*;",
        "super::research_tools"
    ));
    assert!(contains_ident_path(
        "use super::research_tools::*;",
        "research_tools"
    ));
    assert!(contains_ident_path(
        "pub fn init() { super::learning_tools::register(); }",
        "super::learning_tools"
    ));
    assert!(contains_ident_path(
        "use crate::commands::research::*;",
        "commands::research"
    ));
    assert!(contains_ident_path(
        "let _ = research::library::list();",
        "research::"
    ));
    assert!(contains_ident_path(
        r#"include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../skills/research/lit/skill.yaml"))"#,
        "skills/research/"
    ));

    // Must ignore line comments, nested block comments, unrelated identifiers, and prose strings
    assert!(!contains_ident_path(
        "// use super::research_tools::*;\nlet ok = 1;",
        "super::research_tools"
    ));
    assert!(!contains_ident_path(
        "/* outer /* use super::learning_tools::register; */ still comment */\nfn clean() {}",
        "super::learning_tools"
    ));
    assert!(!contains_ident_path(
        "/* skills/research/literature-review */",
        "skills/research/"
    ));
    assert!(!contains_ident_path(
        "crate::db::ensure_research_library_course(&conn);",
        "research_tools"
    ));
    assert!(!contains_ident_path(
        "let my_research_helper = 42;",
        "crate::research"
    ));
    assert!(!contains_ident_path(
        r#"let msg = "do not use super::research_tools in learning_tools";"#,
        "super::research_tools"
    ));
    // Quote char literal `'"'` must not flip string literal scanning state
    assert!(contains_ident_path(
        "let quote = '\"';\nuse super::research_tools::*;",
        "super::research_tools"
    ));
}
