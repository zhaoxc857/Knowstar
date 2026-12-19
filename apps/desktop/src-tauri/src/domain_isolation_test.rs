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

    const FORBIDDEN_RESEARCH_REFS: &[&str] = &[
        "crate::research",
        "research::",
        "super::research",
        "research_tools",
        "commands::research",
        "research_registry",
        "skills/research/",
    ];
    const FORBIDDEN_LEARNING_REFS: &[&str] = &[
        "crate::learning",
        "learning::",
        "super::learning",
        "learning_tools",
        "commands::learning",
        "crate::tutor",
        "tutor::",
        "skills/builtin/",
    ];

    // 1. src/learning/** (+ src/tutor/**) -> zero references to Research domain
    let mut learning_dir_files = Vec::new();
    collect_rs_files(&src_root.join("learning"), &mut learning_dir_files);
    collect_rs_files(&src_root.join("tutor"), &mut learning_dir_files);
    learning_dir_files.sort();
    assert!(
        !learning_dir_files.is_empty(),
        "expected Learning/Tutor domain files under src/learning/ and src/tutor/"
    );
    let learning_dir_violations =
        scan_forbidden_patterns(&learning_dir_files, &src_root, FORBIDDEN_RESEARCH_REFS);
    assert!(
        learning_dir_violations.is_empty(),
        "src/learning/** and src/tutor/** must NEVER reference Research modules:\n{}",
        learning_dir_violations.join("\n")
    );

    // 2. src/research/** -> zero references to Learning/Tutor domain or skills/builtin/
    let mut research_dir_files = Vec::new();
    collect_rs_files(&src_root.join("research"), &mut research_dir_files);
    research_dir_files.sort();
    assert!(
        !research_dir_files.is_empty(),
        "expected Research domain files under src/research/"
    );
    let research_dir_violations =
        scan_forbidden_patterns(&research_dir_files, &src_root, FORBIDDEN_LEARNING_REFS);
    assert!(
        research_dir_violations.is_empty(),
        "src/research/** must NEVER reference Learning modules:\n{}",
        research_dir_violations.join("\n")
    );

    // 3. src/commands/learning.rs -> zero references to Research domain
    let commands_learning = vec![src_root.join("commands").join("learning.rs")];
    let commands_learning_violations =
        scan_forbidden_patterns(&commands_learning, &src_root, FORBIDDEN_RESEARCH_REFS);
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
            "skills/research/",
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
            "tutor::",
            "skills/builtin/",
        ],
    );
    assert!(
        tools_research_violations.is_empty(),
        "src/tools/research_tools.rs must NEVER reference Learning tools/modules:\n{}",
        tools_research_violations.join("\n")
    );

    // 6. src/skills/registry.rs -> forbid Research modules and skills/research/ assets
    let skills_registry = vec![src_root.join("skills").join("registry.rs")];
    let skills_registry_violations =
        scan_forbidden_patterns(&skills_registry, &src_root, FORBIDDEN_RESEARCH_REFS);
    assert!(
        skills_registry_violations.is_empty(),
        "src/skills/registry.rs must NEVER embed or reference Research skills/modules:\n{}",
        skills_registry_violations.join("\n")
    );

    // 7. src/commands/research.rs -> symmetric guard forbidding all Learning/Tutor modules
    let commands_research = vec![src_root.join("commands").join("research.rs")];
    let commands_research_violations =
        scan_forbidden_patterns(&commands_research, &src_root, FORBIDDEN_LEARNING_REFS);
    assert!(
        commands_research_violations.is_empty(),
        "src/commands/research.rs must NEVER reference Learning/Tutor modules:\n{}",
        commands_research_violations.join("\n")
    );

    // 8. src/skills/research_registry.rs -> symmetric guard forbidding Learning/Tutor & skills/builtin/
    let skills_research_registry = vec![src_root.join("skills").join("research_registry.rs")];
    let skills_research_violations =
        scan_forbidden_patterns(&skills_research_registry, &src_root, FORBIDDEN_LEARNING_REFS);
    assert!(
        skills_research_violations.is_empty(),
        "src/skills/research_registry.rs must NEVER embed or reference Learning/Tutor modules or skills/builtin/:\n{}",
        skills_research_violations.join("\n")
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn research_db_read_enforces_query_only_and_runs_concurrently_while_writer_locked() {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use rusqlite::params;
    use serde_json::json;
    use tempfile::tempdir;

    use crate::db::{now_millis, open_db};
    use crate::llm::ToolCall;
    use crate::llm::gateway::LlmGateway;
    use crate::research::linter::run_manuscript_linters;
    use crate::research::workbench::{
        ManuscriptSectionUpsertInput, ResearchCharterUpsertInput, ResearchDatasetSpecUpsertInput,
        ResearchExperimentPlanUpsertInput, ResultFactStatus, ResultFactUpsertInput, upsert_charter,
        upsert_dataset_spec, upsert_experiment_plan, upsert_manuscript_section, upsert_result_fact,
    };
    use crate::research::{
        CitationExportFormat, CitationExportInput, PaperCreateInput, PaperNoteKind,
        PaperNoteUpsertInput, ResearchProjectInput, research_citation_graph_get,
        research_citations_export, research_compare_matrix_export_csv, research_note_export_md,
        research_note_upsert, research_paper_create, research_project_upsert,
    };
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use crate::state::AppState;
    use crate::tools::ToolRegistry;
    use crate::tools::registry::ToolContext;

    let dir = tempdir().unwrap();
    let db_path = dir.path().join("knowstar_research_ro.db");
    let conn = open_db(&db_path).unwrap();
    let http = crate::http_client();
    let llm = Arc::new(LlmGateway::new(http.clone()));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
    });
    state.init_read_pool(&db_path).unwrap();
    assert!(state.has_read_pool(), "expected file-backed WAL read pool");

    // 1. Verify pooled reader connection physically enforces PRAGMA query_only = 1
    {
        let ro = state.db_read().unwrap();
        assert!(ro.is_pooled(), "expected pooled read-only connection");
        let query_only: i64 = ro
            .query_row("PRAGMA query_only;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(query_only, 1, "pooled reader must enforce PRAGMA query_only = ON");
        assert!(
            ro.execute("DELETE FROM paper", []).is_err(),
            "any write attempt on db_read() must be rejected by SQLite"
        );
    }

    // 2. Seed representative Research Hub & Workbench data on the writer connection
    let (project_id, paper_a_id, paper_b_id, matrix_artifact_id) = {
        let writer = state.db.lock().unwrap();
        let proj = research_project_upsert(
            &writer,
            ResearchProjectInput {
                title: "Concurrent WAL Research Pool".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let pa = research_paper_create(
            &writer,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                doi: Some("10.5555/3295222.3295349".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let pb = research_paper_create(
            &writer,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "FlashAttention-3".to_string(),
                authors: Some(vec!["Jay Shah".to_string(), "Tri Dao".to_string()]),
                year: Some(2024),
                venue: Some("NeurIPS".to_string()),
                arxiv_id: Some("2407.08608".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_note_upsert(
            &writer,
            PaperNoteUpsertInput {
                id: None,
                paper_id: pa.id.clone(),
                page_number: Some(2),
                quote_text: Some("Multi-head self-attention".to_string()),
                content_md: "Eliminates recurrence.".to_string(),
                note_kind: Some(PaperNoteKind::Method),
            },
        )
        .unwrap();
        let now = now_millis();
        writer
            .execute(
                "INSERT INTO paper_citation_edge (
                    id, source_paper_id, target_paper_id, target_external_id, target_title,
                    target_year, target_authors_json, target_doi, target_arxiv_id,
                    target_citation_count, edge_kind, fetched_at
                 ) VALUES ('edge_1', ?1, NULL, 'arxiv:2407.08608', 'FlashAttention-3', 2024, '[\"Tri Dao\"]', NULL, '2407.08608', 420, 'cited_by', ?2)",
                params![&pa.id, now],
            )
            .unwrap();
        upsert_charter(
            &writer,
            ResearchCharterUpsertInput {
                project_id: proj.id.clone(),
                rq: Some("Can WAL readers run lock-free during writes?".to_string()),
                target_venue: Some("neurips".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_result_fact(
            &writer,
            ResultFactUpsertInput {
                project_id: proj.id.clone(),
                fact_code: Some("N001".to_string()),
                metric: "Throughput".to_string(),
                value: "98.4".to_string(),
                unit: Some("%".to_string()),
                status: Some(ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_dataset_spec(
            &writer,
            ResearchDatasetSpecUpsertInput {
                project_id: proj.id.clone(),
                name: "LongBench-Clean".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_experiment_plan(
            &writer,
            ResearchExperimentPlanUpsertInput {
                project_id: proj.id.clone(),
                title: "Concurrency Scaling".to_string(),
                bound_fact_codes: Some(vec!["N001".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_manuscript_section(
            &writer,
            ManuscriptSectionUpsertInput {
                project_id: proj.id.clone(),
                slug: "results".to_string(),
                title: "Results".to_string(),
                draft_md: Some("Throughput reaches {{fact:N001}} \\cite{vaswani2017attention}.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let art_id = "art_matrix_ro_test".to_string();
        writer
            .execute(
                "INSERT INTO artifact (
                    id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at
                 ) VALUES (?1, 'ks.research.compare-matrix', 'research', 'document', 'Matrix', '| Paper | Score |\n|---|---|\n| Attention | 98.4 |\n', 'en-US', '{}', ?2, ?2)",
                params![&art_id, now],
            )
            .unwrap();
        (proj.id, pa.id, pb.id, art_id)
    };

    // 3. Hold the exclusive writer mutex on a separate OS thread while concurrent Research
    //    readers & ReadOnly tools run! If any path touched `state.db.lock()`, this would deadlock.
    let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let writer_state = Arc::clone(&state);
    let writer_holder = std::thread::spawn(move || {
        let _held_writer = writer_state.db.lock().unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    locked_rx.recv().unwrap();

    let st1 = Arc::clone(&state);
    let pids = vec![paper_a_id.clone(), paper_b_id.clone()];
    let note_md_path = dir.path().join("notes_out.md");
    let csv_out_path = dir.path().join("matrix_out.csv");
    let pa_clone = paper_a_id.clone();
    let proj_clone = project_id.clone();
    let art_clone = matrix_artifact_id.clone();

    let blocking_reads = tokio::task::spawn_blocking(move || {
        let ro = st1.db_read().unwrap();
        assert!(ro.is_pooled());
        let bib = research_citations_export(
            &ro,
            CitationExportInput {
                paper_ids: pids,
                format: CitationExportFormat::Bibtex,
                output_path: None,
                include_notes: Some(true),
            },
        )
        .unwrap();
        assert_eq!(bib.count, 2);
        assert!(bib.content.contains("Eliminates recurrence."));

        let md_res =
            research_note_export_md(&ro, &pa_clone, &note_md_path.to_string_lossy()).unwrap();
        assert!(md_res.bytes_written > 0);

        let csv_res = research_compare_matrix_export_csv(
            &ro,
            &art_clone,
            &csv_out_path.to_string_lossy(),
        )
        .unwrap();
        assert!(csv_res.bytes_written > 0);

        let graph = research_citation_graph_get(&ro, None, Some(&proj_clone)).unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);

        let lint = run_manuscript_linters(&ro, &proj_clone).unwrap();
        assert_eq!(lint.error_count, 0);
    });

    let reg = ToolRegistry::with_research_tools();
    let ctx = ToolContext {
        state: Arc::clone(&state),
        scope_kind: "research_project".to_string(),
        scope_id: project_id.clone(),
        session_id: None,
        task_id: None,
        agent_id: "claim-citation-auditor".to_string(),
    };
    let allow_all_ro = vec![
        "read_paper_summary".to_string(),
        "run_manuscript_linters".to_string(),
        "lookup_result_facts".to_string(),
        "list_dataset_specs".to_string(),
        "list_experiment_plans".to_string(),
    ];

    let concurrent_work = async {
        blocking_reads.await.unwrap();
        for (id, name, args) in [
            ("t1", "read_paper_summary", json!({ "paperId": paper_a_id })),
            ("t2", "run_manuscript_linters", json!({})),
            ("t3", "lookup_result_facts", json!({ "factCodes": ["N001"] })),
            ("t4", "list_dataset_specs", json!({})),
            ("t5", "list_experiment_plans", json!({})),
        ] {
            let out = reg
                .dispatch_allowed(
                    &allow_all_ro,
                    &ToolCall {
                        id: id.to_string(),
                        name: name.to_string(),
                        arguments_json: args.to_string(),
                    },
                    &ctx,
                )
                .await
                .unwrap();
            assert!(!out.is_error, "ReadOnly tool {name} failed under PRAGMA query_only");
        }
    };

    tokio::time::timeout(Duration::from_secs(5), concurrent_work)
        .await
        .expect("Research db_read() paths deadlocked on held writer mutex!");

    release_tx.send(()).unwrap();
    writer_holder.join().unwrap();
}
