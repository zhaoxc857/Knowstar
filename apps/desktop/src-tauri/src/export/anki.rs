use std::collections::HashSet;
use std::path::PathBuf;

use rusqlite::{params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::sidecar::{ExportAnkiCard, ExportAnkiParams};
use crate::state::AppState;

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
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create export directory {}: {e}",
                parent.display()
            ))
        })?;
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

    let cards: Vec<ExportAnkiCard> = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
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
        for row in rows {
            let (id, front, back, tags_json, course_title) = row?;
            if let Some(ref set) = keep_ids
                && !set.contains(&id)
            {
                continue;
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
        collected
    };

    if cards.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    match req.format {
        AnkiExportFormat::Apkg => {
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
            std::fs::write(&output_path, csv.as_bytes()).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to write Anki CSV {}: {e}",
                    output_path.display()
                ))
            })?;
            Ok(ExportAnkiResult {
                output_path: output_path.to_string_lossy().into_owned(),
                format: AnkiExportFormat::Csv,
                card_count: count,
                bytes_written: csv.len() as u64,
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
}
