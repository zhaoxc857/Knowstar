use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rusqlite::{params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::settings::get_settings;
use crate::sidecar::{ExportAnkiCard, ExportAnkiParams};
use crate::state::AppState;
use crate::tasks::repo::extract_citation_chunk_ids;
use crate::tasks::{ResolvedChunk, chunks_resolve};

use super::preprocess::preprocess_anki_card_pair;
use super::{atomic_write_bytes, ensure_output_parent_dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnkiExportFormat {
    Apkg,
    Csv,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportAnkiRequest {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub card_ids: Option<Vec<String>>,
    pub format: AnkiExportFormat,
    pub output_path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub deck_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportAnkiResult {
    pub output_path: String,
    pub format: AnkiExportFormat,
    pub card_count: usize,
    pub bytes_written: u64,
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn sanitize_anki_tag(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push('_');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn sanitize_anki_tags(raw_tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in raw_tags {
        if let Some(tag) = sanitize_anki_tag(raw) {
            let key = tag.to_lowercase();
            if seen.insert(key) {
                out.push(tag);
            }
        }
    }
    out
}

fn strip_residual_cite_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    let mut in_fence: Option<(char, usize)> = None;

    while idx < bytes.len() {
        let line_start = idx == 0 || bytes[idx - 1] == b'\n';
        if line_start {
            let line_end = input[idx..].find('\n').map_or(input.len(), |rel| idx + rel);
            let trimmed = input[idx..line_end].trim_start();
            if let Some((fc, flen)) = in_fence {
                out.push_str(&input[idx..line_end]);
                if line_end < input.len() {
                    out.push('\n');
                    idx = line_end + 1;
                } else {
                    idx = line_end;
                }
                let run = trimmed.bytes().take_while(|&b| b == fc as u8).count();
                if run >= flen && trimmed[run..].trim().is_empty() {
                    in_fence = None;
                }
                continue;
            }
            if let Some(first) = trimmed.chars().next()
                && (first == '`' || first == '~')
            {
                let run = trimmed.bytes().take_while(|&b| b == first as u8).count();
                let info = trimmed[run..].trim();
                if run >= 3 && (first == '~' || !info.contains('`')) {
                    in_fence = Some((first, run));
                    out.push_str(&input[idx..line_end]);
                    if line_end < input.len() {
                        out.push('\n');
                        idx = line_end + 1;
                    } else {
                        idx = line_end;
                    }
                    continue;
                }
            }
        }

        if bytes[idx] == b'`' {
            let mut ticks = 0usize;
            while idx + ticks < bytes.len() && bytes[idx + ticks] == b'`' {
                ticks += 1;
            }
            let closer = "`".repeat(ticks);
            if let Some(rel_close) = input[idx + ticks..].find(&closer) {
                let end = idx + ticks + rel_close + ticks;
                out.push_str(&input[idx..end]);
                idx = end;
                continue;
            }
            out.push_str(&input[idx..idx + ticks]);
            idx += ticks;
            continue;
        }

        if input[idx..].starts_with("[[cite:")
            && let Some(rel_end) = input[idx + 7..].find("]]")
            && !input[idx + 7..idx + 7 + rel_end].contains('\n')
        {
            let inner = &input[idx + 7..idx + 7 + rel_end];
            if let Some((_, raw_label)) = inner.split_once('|') {
                let label = raw_label.trim();
                if !label.is_empty() {
                    out.push('[');
                    out.push_str(label);
                    out.push(']');
                }
            } else {
                let after = &input[idx + 7 + rel_end + 2..];
                if out.ends_with(' ')
                    && after
                        .chars()
                        .next()
                        .is_none_or(|c| matches!(c, ' ' | '\n' | '\r' | '.' | ',' | ';' | ':' | '!' | '?'))
                {
                    out.pop();
                }
            }
            idx = idx + 7 + rel_end + 2;
            continue;
        }

        let ch = input[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }

    out
}

fn clean_anki_rendered_segment(raw_md: &str) -> String {
    let cleaned = strip_residual_cite_tokens(raw_md);

    let mut filtered_lines: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        let is_empty_sources_header = matches!(
            trimmed,
            "Sources:" | "Sources：" | "依据:" | "依据："
        );
        if is_empty_sources_header {
            continue;
        }
        if trimmed.is_empty() {
            if !prev_blank && !filtered_lines.is_empty() {
                filtered_lines.push(String::new());
                prev_blank = true;
            }
        } else {
            filtered_lines.push(line.trim_end().to_string());
            prev_blank = false;
        }
    }
    while filtered_lines.last().is_some_and(|l| l.is_empty()) {
        filtered_lines.pop();
    }

    filtered_lines.join("\n").trim().to_string()
}

#[cfg(test)]
fn format_anki_card_field(
    raw: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> String {
    let (front_md, _, _) = preprocess_anki_card_pair(raw, "", citations, out_lang);
    clean_anki_rendered_segment(&front_md)
}

fn format_anki_card_pair(
    raw_front: &str,
    raw_back: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> Option<(String, String)> {
    let (front_md, back_md, refs_md) =
        preprocess_anki_card_pair(raw_front, raw_back, citations, out_lang);
    let front = clean_anki_rendered_segment(&front_md);
    let mut back = clean_anki_rendered_segment(&back_md);
    if front.is_empty() || back.is_empty() {
        return None;
    }
    let refs_trimmed = refs_md.trim();
    if !refs_trimmed.is_empty() {
        back.push_str("\n\n");
        back.push_str(refs_trimmed);
    }
    Some((front, back))
}

pub async fn export_anki(state: &AppState, req: ExportAnkiRequest) -> AppResult<ExportAnkiResult> {
    let out_trimmed = req.output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let keep_ids: Option<HashSet<String>> = match req.card_ids.as_ref() {
        None => None,
        Some(ids) => {
            let set: HashSet<String> = ids
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if set.is_empty() {
                return Err(AppError::invalid_input("No flashcards selected to export"));
            }
            Some(set)
        }
    };
    let output_path = PathBuf::from(out_trimmed);
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, not a directory: {}",
            output_path.display()
        )));
    }

    let explicit_deck = req
        .deck_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| explicit_deck.clone())
        .unwrap_or_else(|| "KnowStar Deck".to_string());

    let (cards, citations, out_lang): (Vec<ExportAnkiCard>, HashMap<String, ResolvedChunk>, String) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let settings = get_settings(&conn)?;
        let out_lang = settings
            .output_lang
            .clone()
            .unwrap_or_else(|| settings.ui_lang.clone());
        let mut clauses = vec![
            "fc.deleted_at IS NULL".to_string(),
            "c.deleted_at IS NULL".to_string(),
            "(kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
        ];
        let mut bind: Vec<SqlValue> = Vec::new();
        let mut idx = 1usize;

        if let Some(cid) = req
            .course_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!("fc.course_id = ?{idx}"));
            bind.push(SqlValue::Text(cid.to_string()));
            idx += 1;
        }

        if let Some(pid) = req
            .plan_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!(
                "(
                    kp_raw.material_id IN (
                        SELECT pm0.material_id
                        FROM plan_material pm0
                        JOIN material m0 ON m0.id = pm0.material_id
                        WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                    )
                    OR (
                        (kp_raw.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx}))
                        AND (
                            fc.course_id = (SELECT course_id FROM study_plan WHERE id = ?{idx} AND deleted_at IS NULL)
                            OR fc.course_id IN (
                                SELECT DISTINCT m2.course_id
                                FROM plan_material pm2
                                JOIN material m2 ON m2.id = pm2.material_id
                                WHERE pm2.plan_id = ?{idx} AND m2.deleted_at IS NULL
                            )
                        )
                    )
                )"
            ));
            bind.push(SqlValue::Text(pid.to_string()));
            idx += 1;
        }

        if let Some(kid) = req
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!("(kp.id IS NOT NULL AND fc.kp_id = ?{idx})"));
            bind.push(SqlValue::Text(kid.to_string()));
        }

        let sql = format!(
            "SELECT fc.id, fc.front, fc.back, fc.tags_json, c.title
             FROM flashcard fc
             JOIN course c ON c.id = fc.course_id
             LEFT JOIN knowledge_point kp ON kp.id = fc.kp_id AND kp.deleted_at IS NULL
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = fc.kp_id
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE {}
             ORDER BY fc.created_at ASC, fc.id ASC",
            clauses.join(" AND ")
        );

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;

        let mut collected = Vec::new();
        let mut all_cited_ids = Vec::new();
        let mut seen_cited_ids = HashSet::new();
        for row in rows {
            let (id, front, back, tags_json, course_title) = row?;
            if let Some(ref set) = keep_ids
                && !set.contains(&id)
            {
                continue;
            }
            for cid in extract_citation_chunk_ids(&front)
                .into_iter()
                .chain(extract_citation_chunk_ids(&back))
            {
                if seen_cited_ids.insert(cid.clone()) {
                    all_cited_ids.push(cid);
                }
            }
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let deck = explicit_deck
                .clone()
                .unwrap_or_else(|| format!("KnowStar::{course_title}"));
            collected.push(ExportAnkiCard {
                front,
                back,
                tags,
                deck: Some(deck),
            });
        }
        let resolved = chunks_resolve(&conn, &all_cited_ids)?;
        let citations: HashMap<String, ResolvedChunk> = resolved
            .into_iter()
            .map(|c| (c.chunk_id.clone(), c))
            .collect();
        (collected, citations, out_lang)
    };

    if cards.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    let cards: Vec<ExportAnkiCard> = cards
        .into_iter()
        .filter_map(|card| {
            let (front, back) =
                format_anki_card_pair(&card.front, &card.back, &citations, &out_lang)?;
            Some(ExportAnkiCard {
                front,
                back,
                tags: sanitize_anki_tags(&card.tags),
                deck: card.deck,
            })
        })
        .collect();

    if cards.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    match req.format {
        AnkiExportFormat::Apkg => {
            ensure_output_parent_dir(&output_path)?;
            let resp = state
                .sidecar
                .export_anki(ExportAnkiParams {
                    title,
                    cards,
                    output_path: output_path.to_string_lossy().into_owned(),
                })
                .await?;
            let meta_bytes = std::fs::metadata(&output_path)
                .map(|m| m.len())
                .unwrap_or(0);
            Ok(ExportAnkiResult {
                output_path: resp.path,
                format: AnkiExportFormat::Apkg,
                card_count: resp.card_count,
                bytes_written: meta_bytes,
            })
        }
        AnkiExportFormat::Csv => {
            let mut csv = String::from("\u{FEFF}front,back,tags,deck\r\n");
            let count = cards.len();
            for card in cards {
                let tags_joined = card.tags.join(" ");
                let deck_str = card.deck.unwrap_or_else(|| title.clone());
                csv.push_str(&format!(
                    "{},{},{},{}\r\n",
                    csv_escape(&card.front),
                    csv_escape(&card.back),
                    csv_escape(&tags_joined),
                    csv_escape(&deck_str),
                ));
            }
            let bytes_written = atomic_write_bytes(&output_path, csv.as_bytes())?;
            Ok(ExportAnkiResult {
                output_path: output_path.to_string_lossy().into_owned(),
                format: AnkiExportFormat::Csv,
                card_count: count,
                bytes_written,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_db};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    #[tokio::test]
    async fn export_anki_distinguishes_explicit_empty_card_ids_from_none() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki.db")).unwrap();
        let course = course_create(&conn, "Anki Selection Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_1', ?1, 'Front 1', 'Back 1', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_2', ?1, 'Front 2', 'Back 2', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let empty_err = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec![]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("empty_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(empty_err.code, "invalid_input");

        let blank_err = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["   ".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("blank_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(blank_err.code, "invalid_input");

        let missing_err = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["does_not_exist".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("missing_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, "invalid_input");

        let one_path = dir.path().join("one.csv");
        let one_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["fc_1".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: one_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(one_res.card_count, 1);
        let one_csv = std::fs::read_to_string(&one_path).unwrap();
        assert!(one_csv.contains("Front 1") && !one_csv.contains("Front 2"));

        let all_path = dir.path().join("all.csv");
        let all_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: all_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(all_res.card_count, 2);
    }

    #[tokio::test]
    async fn export_anki_excludes_flashcards_from_soft_deleted_material() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_mat_del.db")).unwrap();
        let course = course_create(&conn, "Anki Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_a1', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_a2', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_a1', ?1, 'mat_a1', 'KP A1', 'S1', ?2, ?2),
                    ('kp_a2', ?1, 'mat_a2', 'KP A2', 'S2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_a1', ?1, 'kp_a1', 'Deleted Mat Front', 'B1', '[]', ?2, ?2),
                    ('fc_a2', ?1, 'kp_a2', 'Active Mat Front', 'B2', '[]', ?2, ?2),
                    ('fc_null', ?1, NULL, 'Standalone Front', 'B3', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Anki Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_a1".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mat_a1").unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let course_csv_path = dir.path().join("course.csv");
        let course_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: course_csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(course_res.card_count, 2);
        let course_csv = std::fs::read_to_string(&course_csv_path).unwrap();
        assert!(!course_csv.contains("Deleted Mat Front"));
        assert!(course_csv.contains("Active Mat Front"));
        assert!(course_csv.contains("Standalone Front"));

        let plan_csv_path = dir.path().join("plan.csv");
        let plan_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: plan_csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(plan_res.card_count, 2);
        let plan_csv = std::fs::read_to_string(&plan_csv_path).unwrap();
        assert!(!plan_csv.contains("Deleted Mat Front"));
        assert!(plan_csv.contains("Standalone Front"));
    }

    #[tokio::test]
    async fn export_anki_plan_excludes_soft_deleted_kp_in_excluded_material() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_excl_del_kp.db")).unwrap();
        let course = course_create(&conn, "Anki Excl Del KP Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('am_in', ?1, 'pdf', 'In.pdf', 'in.pdf', 'a', 'ready', ?2, ?2),
                    ('am_ex', ?1, 'pdf', 'Ex.pdf', 'ex.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_am_in', ?1, 'am_in', 'KP In', 'S1', ?2, ?2, NULL),
                    ('kp_am_ex_del', ?1, 'am_ex', 'KP Ex Del', 'S2', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_am_in', ?1, 'kp_am_in', 'FC_IN_PLAN', 'B1', '[]', ?2, ?2),
                    ('fc_am_ex_del', ?1, 'kp_am_ex_del', 'FC_FROM_EXCLUDED_MAT_DEL_KP', 'B2', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Anki In Only".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id),
                material_ids: vec!["am_in".to_string()],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_csv = dir.path().join("excl_del_kp.csv");
        let res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: out_csv.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(res.card_count, 1);
        let csv = std::fs::read_to_string(&out_csv).unwrap();
        assert!(csv.contains("FC_IN_PLAN"));
        assert!(!csv.contains("FC_FROM_EXCLUDED_MAT_DEL_KP"));
    }

    #[tokio::test]
    async fn export_anki_soft_deleted_kp_aligns_plan_and_kp_filters() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_soft_kp.db")).unwrap();
        let course = course_create(&conn, "Anki Soft KP Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('am_act', ?1, 'pdf', 'Act.pdf', 'act.pdf', 'a', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_soft', ?1, 'am_act', 'KP Soft', 'S', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_soft', ?1, 'kp_soft', 'FC_SOFT', 'B', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Soft KP Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["am_act".to_string()],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let plan_csv = dir.path().join("plan_soft.csv");
        let plan_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: plan_csv.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(plan_res.card_count, 1);

        let kp_err = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: None,
                plan_id: None,
                kp_id: Some("kp_soft".to_string()),
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("kp_soft.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(kp_err.code, "invalid_input");
    }

    #[tokio::test]
    async fn export_anki_csv_and_apkg_resolve_citations_and_strip_unresolved_tokens() {
        use futures_util::future::BoxFuture;

        use crate::materials::material_delete;
        use crate::settings::{AppSettings, Theme, set_settings};
        use crate::sidecar::{
            DocTree, EmbedParams, EmbedResponse, ExportAnkiResponse, OcrParams, OcrResponse,
            ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
        };

        struct CaptureAnkiSidecar {
            captured: Arc<Mutex<Option<ExportAnkiParams>>>,
        }

        impl SidecarClient for CaptureAnkiSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async { Ok(SidecarInfo::default()) })
            }
            fn parse(
                &self,
                _params: ParseParams,
                _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                unreachable!()
            }
            fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
                unreachable!()
            }
            fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                unreachable!()
            }
            fn export_anki(
                &self,
                params: ExportAnkiParams,
            ) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
                let count = params.cards.len();
                let out = params.output_path.clone();
                *self.captured.lock().unwrap() = Some(params);
                Box::pin(async move {
                    std::fs::write(&out, b"MOCK_APKG").unwrap();
                    Ok(ExportAnkiResponse {
                        path: out,
                        card_count: count,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_cites.db")).unwrap();
        let course = course_create(&conn, "Linear Algebra", None).unwrap();
        let now = now_millis();

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles: HashMap::new(),
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_active', ?1, 'pdf', 'LA Textbook', 'la.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_deleted', ?1, 'pdf', 'Deleted Book', 'del.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_active', 'mat_active', NULL, 0, 1, 'Spectral Theorem', 4, 5),
                    ('sec_deleted', 'mat_deleted', NULL, 0, 1, 'Hidden Sec', 1, 1)",
            [],
        )
        .unwrap();

        let active_cid = "0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let deleted_cid = "0193ffff-0000-1111-2222-333333333333";
        let missing_cid = "0193dead-beef-0000-0000-000000000000";

        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, 'sec_active', 'mat_active', 0, 'Symmetric matrices are orthogonally diagonalizable.', 4, 4, NULL, 10),
                    (?2, 'sec_deleted', 'mat_deleted', 0, 'Deleted secret excerpt.', 9, 9, NULL, 5)",
            params![active_cid, deleted_cid],
        )
        .unwrap();
        material_delete(&mut conn, "mat_deleted").unwrap();

        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_cite_ok', ?1, 'What is the Spectral Theorem? [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]',
                     'Symmetric matrices are orthogonally diagonalizable.\n\n> **Hint**: Real eigenvalues\n\nSources: [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]', '[\"eigen\"]', ?2, ?2),
                    ('fc_cite_del', ?1, 'Deleted source card',
                     'Body text\n\nSources: [[cite:0193ffff-0000-1111-2222-333333333333]] [[cite:0193dead-beef-0000-0000-000000000000|p.7]]', '[]', ?2, ?2),
                    ('fc_cite_empty_src', ?1, 'Empty sources header check',
                     'Keep this body.\n\nSources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let captured = Arc::new(Mutex::new(None));
        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(CaptureAnkiSidecar {
                captured: Arc::clone(&captured),
            }),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // 1. Verify CSV export resolves active citations and strips raw UUID tokens & empty Sources:
        let csv_path = dir.path().join("cites.csv");
        export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();

        let csv_content = std::fs::read_to_string(&csv_path).unwrap();
        assert!(!csv_content.contains("[[cite:"), "CSV leaked raw [[cite: token: {csv_content}");
        assert!(!csv_content.contains(active_cid), "CSV leaked active UUID: {csv_content}");
        assert!(!csv_content.contains(deleted_cid), "CSV leaked deleted UUID: {csv_content}");
        assert!(!csv_content.contains(missing_cid), "CSV leaked missing UUID: {csv_content}");
        assert!(!csv_content.contains("Deleted secret excerpt"), "CSV leaked deleted material text");
        assert!(csv_content.contains("[p.4][1]"), "CSV missing formatted citation ref: {csv_content}");
        assert!(csv_content.contains("LA Textbook"), "CSV missing resolved material title: {csv_content}");
        assert!(csv_content.contains("Spectral Theorem"), "CSV missing resolved section title: {csv_content}");
        assert!(csv_content.contains("Keep this body."));
        assert!(
            !csv_content.contains("Keep this body.\n\nSources:"),
            "CSV left dangling empty Sources: header: {csv_content}"
        );

        // 2. Verify APKG sidecar payload receives formatted cards without raw [[cite:...]] tokens
        let apkg_path = dir.path().join("cites.apkg");
        export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();

        let sent = captured.lock().unwrap().take().expect("sidecar export_anki called");
        assert_eq!(sent.cards.len(), 3);
        for c in &sent.cards {
            assert!(!c.front.contains("[[cite:"), "APKG front leaked [[cite:: {}", c.front);
            assert!(!c.back.contains("[[cite:"), "APKG back leaked [[cite:: {}", c.back);
            assert!(!c.front.contains(active_cid) && !c.back.contains(active_cid));
            assert!(!c.back.contains(deleted_cid) && !c.back.contains(missing_cid));
        }
        assert!(sent.cards[0].back.contains("Body text"));
        assert!(sent.cards[0].back.contains("[p.7]"));
        assert_eq!(sent.cards[1].back, "Keep this body.");
        assert_eq!(sent.cards[2].front, "What is the Spectral Theorem? [p.4][1]");
        assert!(
            !sent.cards[2].front.contains("## References")
                && !sent.cards[2].front.contains("orthogonally diagonalizable"),
            "flashcard front must NEVER append spoiler reference excerpts: {}",
            sent.cards[2].front
        );
        assert!(sent.cards[2].back.contains("## References"));
        assert!(sent.cards[2].back.contains("LA Textbook"));
    }

    #[test]
    fn format_anki_card_pair_merges_front_and_back_citations_onto_back_only() {
        let mut citations = HashMap::new();
        citations.insert(
            "ck_front".to_string(),
            ResolvedChunk {
                chunk_id: "ck_front".to_string(),
                material_id: "m1".to_string(),
                material_title: "Book A".to_string(),
                section_id: "s1".to_string(),
                section_title: "Sec 1".to_string(),
                page_start: 10,
                page_end: 10,
                bbox_json: None,
                snippet: "SPOILER_ANSWER_FROM_FRONT_CHUNK".to_string(),
            },
        );
        citations.insert(
            "ck_back".to_string(),
            ResolvedChunk {
                chunk_id: "ck_back".to_string(),
                material_id: "m1".to_string(),
                material_title: "Book A".to_string(),
                section_id: "s2".to_string(),
                section_title: "Sec 2".to_string(),
                page_start: 22,
                page_end: 22,
                bbox_json: None,
                snippet: "ADDITIONAL_BACK_EXCERPT".to_string(),
            },
        );

        let (front, back) = format_anki_card_pair(
            "Define X [[cite:ck_front|p.10]]",
            "X is Y [[cite:ck_front|p.10]] and Z [[cite:ck_back|p.22]].",
            &citations,
            "en-US",
        )
        .unwrap();

        assert_eq!(front, "Define X [p.10][1]");
        assert!(!front.contains("SPOILER_ANSWER_FROM_FRONT_CHUNK"));
        assert!(!front.contains("## References"));
        assert!(back.contains("X is Y [p.10][1] and Z [p.22][2]."));
        assert!(back.contains("| [1] | Book A | Sec 1 | p.10 | SPOILER_ANSWER_FROM_FRONT_CHUNK |"));
        assert!(back.contains("| [2] | Book A | Sec 2 | p.22 | ADDITIONAL_BACK_EXCERPT |"));
        assert_eq!(back.matches("## References").count(), 1);
    }

    #[tokio::test]
    async fn export_anki_skips_cite_only_and_sources_only_cards_without_leaking_tokens() {
        use futures_util::future::BoxFuture;

        use crate::settings::{AppSettings, Theme, set_settings};
        use crate::sidecar::{
            DocTree, EmbedParams, EmbedResponse, ExportAnkiResponse, OcrParams, OcrResponse,
            ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
        };

        struct CaptureAnkiSidecar {
            captured: Arc<Mutex<Option<ExportAnkiParams>>>,
        }

        impl SidecarClient for CaptureAnkiSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async { Ok(SidecarInfo::default()) })
            }
            fn parse(
                &self,
                _params: ParseParams,
                _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                unreachable!()
            }
            fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
                unreachable!()
            }
            fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                unreachable!()
            }
            fn export_anki(
                &self,
                params: ExportAnkiParams,
            ) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
                let count = params.cards.len();
                let out = params.output_path.clone();
                *self.captured.lock().unwrap() = Some(params);
                Box::pin(async move {
                    std::fs::write(&out, b"MOCK_APKG").unwrap();
                    Ok(ExportAnkiResponse {
                        path: out,
                        card_count: count,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki_cite_only.db")).unwrap();
        let course = course_create(&conn, "Cite Only Course", None).unwrap();
        let now = now_millis();

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles: HashMap::new(),
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let missing_uuid = "0193dead-beef-0000-0000-000000000000";
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_cite_only', ?1, '[[cite:0193dead-beef-0000-0000-000000000000]]',
                     'Sources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2),
                    ('fc_half_empty', ?1, 'Valid Question',
                     'Sources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2),
                    ('fc_valid', ?1, 'What is 2 + 2?', '4', '[\"math\"]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let captured = Arc::new(Mutex::new(None));
        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(CaptureAnkiSidecar {
                captured: Arc::clone(&captured),
            }),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // Direct unit check on format_anki_card_field
        let empty_map = HashMap::new();
        assert_eq!(
            format_anki_card_field("[[cite:0193dead-beef-0000-0000-000000000000]]", &empty_map, "en-US"),
            ""
        );
        assert_eq!(
            format_anki_card_field("Sources: [[cite:0193dead-beef-0000-0000-000000000000]]", &empty_map, "en-US"),
            ""
        );

        // CSV export must skip empty-after-strip cards and never leak [[cite: or UUID
        let csv_path = dir.path().join("cite_only.csv");
        let csv_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(csv_res.card_count, 1);
        let csv_body = std::fs::read_to_string(&csv_path).unwrap();
        assert!(!csv_body.contains("[[cite:"), "CSV leaked [[cite:: {csv_body}");
        assert!(!csv_body.contains(missing_uuid), "CSV leaked UUID: {csv_body}");
        assert!(!csv_body.contains("Valid Question"), "CSV should skip half-empty card: {csv_body}");
        assert!(csv_body.contains("What is 2 + 2?"));

        // APKG export must also skip empty-after-strip cards and never leak [[cite: or UUID
        let apkg_path = dir.path().join("cite_only.apkg");
        let apkg_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(apkg_res.card_count, 1);
        let sent = captured.lock().unwrap().take().expect("sidecar export_anki called");
        assert_eq!(sent.cards.len(), 1);
        assert_eq!(sent.cards[0].front, "What is 2 + 2?");
        assert_eq!(sent.cards[0].back, "4");
        for c in &sent.cards {
            assert!(!c.front.contains("[[cite:") && !c.back.contains("[[cite:"));
            assert!(!c.front.contains(missing_uuid) && !c.back.contains(missing_uuid));
        }

        // Selecting only the cite-only card returns invalid_input instead of sending empty cards to sidecar
        let only_err = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["fc_cite_only".to_string()]),
                format: AnkiExportFormat::Apkg,
                output_path: dir.path().join("only_empty.apkg").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(only_err.code, "invalid_input");
    }

    #[tokio::test]
    async fn export_anki_csv_and_apkg_sanitize_whitespace_and_deduplicate_tags() {
        use futures_util::future::BoxFuture;

        use crate::sidecar::{
            DocTree, EmbedParams, EmbedResponse, ExportAnkiResponse, OcrParams, OcrResponse,
            ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
        };

        struct CaptureTagSidecar {
            captured: Arc<Mutex<Option<ExportAnkiParams>>>,
        }

        impl SidecarClient for CaptureTagSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async { Ok(SidecarInfo::default()) })
            }
            fn parse(
                &self,
                _params: ParseParams,
                _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                unreachable!()
            }
            fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
                unreachable!()
            }
            fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                unreachable!()
            }
            fn export_anki(
                &self,
                params: ExportAnkiParams,
            ) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
                let count = params.cards.len();
                let out = params.output_path.clone();
                *self.captured.lock().unwrap() = Some(params);
                Box::pin(async move {
                    std::fs::write(&out, b"MOCK_APKG").unwrap();
                    Ok(ExportAnkiResponse {
                        path: out,
                        card_count: count,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki_tags.db")).unwrap();
        let course = course_create(&conn, "Tag Parity Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_tags', ?1, 'What is SVD?', 'Singular Value Decomposition',
                     '[\"linear algebra\", \"matrix 101\", \"Linear Algebra\", \"  \"]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let captured = Arc::new(Mutex::new(None));
        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(CaptureTagSidecar {
                captured: Arc::clone(&captured),
            }),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let csv_path = dir.path().join("tags.csv");
        let csv_res = export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(csv_res.card_count, 1);
        let csv_body = std::fs::read_to_string(&csv_path).unwrap();
        let data_line = csv_body.lines().nth(1).expect("CSV data row");
        assert_eq!(
            data_line,
            "What is SVD?,Singular Value Decomposition,linear_algebra matrix_101,KnowStar::Tag Parity Course"
        );

        let apkg_path = dir.path().join("tags.apkg");
        export_anki(
            &state,
            ExportAnkiRequest {
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        let sent = captured.lock().unwrap().take().expect("sidecar export_anki called");
        assert_eq!(
            sent.cards[0].tags,
            vec!["linear_algebra".to_string(), "matrix_101".to_string()]
        );
    }
}
