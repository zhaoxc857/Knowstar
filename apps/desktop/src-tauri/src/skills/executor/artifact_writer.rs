use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::tasks::repo::extract_citation_chunk_ids;

use super::types::{
    FlashcardsEnvelope, KnowledgePointsEnvelope, MistakeClassificationEnvelope,
    MistakeClassificationItem, QuestionsEnvelope, ScopeContext, normalize_question_difficulty,
    normalize_question_kind,
};

pub fn persist_knowledge_points(
    conn: &mut Connection,
    task_id: &str,
    scope: &ScopeContext,
    payload: &KnowledgePointsEnvelope,
) -> AppResult<usize> {
    let now = now_millis();
    let tx = conn.transaction()?;

    let mut title_to_id: HashMap<String, String> = HashMap::new();
    if let Some(ref cid) = scope.course_id {
        let mut existing_stmt = tx.prepare(
            "SELECT kp.id, kp.title
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        let rows = existing_stmt.query_map([cid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (id, title) = r?;
            title_to_id.insert(title.trim().to_lowercase(), id);
        }
    }

    let mut persisted_kps: Vec<(String, Vec<String>)> = Vec::new();
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for knowledge points"))?;
    let allowed_material_ids: HashSet<&str> =
        scope.materials.iter().map(|m| m.0.as_str()).collect();

    for item in &payload.knowledge_points {
        let clean_title = item.title.trim();
        if clean_title.is_empty() {
            continue;
        }

        // Resolve valid chunk IDs strictly within scope.materials (or default_course_id when scope.materials is empty)
        let mut valid_chunk_ids: Vec<String> = Vec::new();
        let mut inferred_material_id = scope.material_id.clone();
        let mut inferred_section_id: Option<String> = None;
        let mut inferred_course_id = default_course_id.clone();

        for raw_cid in &item.chunk_ids {
            let cid = raw_cid.trim();
            if cid.is_empty() {
                continue;
            }
            let row: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT c.material_id, c.section_id, m.course_id
                     FROM chunk c
                     JOIN material m ON m.id = c.material_id
                     WHERE c.id = ?1 AND m.deleted_at IS NULL",
                    [cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((mid, sid, course)) = row {
                let in_scope = if !allowed_material_ids.is_empty() {
                    allowed_material_ids.contains(mid.as_str())
                } else {
                    course == default_course_id
                };
                if !in_scope {
                    continue;
                }
                if !valid_chunk_ids.contains(&cid.to_string()) {
                    valid_chunk_ids.push(cid.to_string());
                }
                if inferred_material_id.is_none() {
                    inferred_material_id = Some(mid);
                }
                if inferred_section_id.is_none() {
                    inferred_section_id = Some(sid);
                }
                inferred_course_id = course;
            }
        }

        if let Some(ref explicit_sec) = item.section_id {
            let sec_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT s.material_id, m.course_id
                     FROM section s
                     JOIN material m ON m.id = s.material_id
                     WHERE s.id = ?1 AND m.deleted_at IS NULL",
                    [explicit_sec.trim()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((sec_mid, sec_cid)) = sec_row {
                let sec_allowed = if !allowed_material_ids.is_empty() {
                    allowed_material_ids.contains(sec_mid.as_str())
                } else {
                    sec_cid == inferred_course_id
                };
                if sec_allowed {
                    inferred_section_id = Some(explicit_sec.trim().to_string());
                }
            }
        }

        let difficulty = item.difficulty.clamp(1, 5);
        let importance = item.importance.clamp(1, 5);
        let tags_json = serde_json::to_string(&item.tags)?;
        let norm_title = clean_title.to_lowercase();

        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM knowledge_point
                 WHERE course_id = ?1
                   AND COALESCE(material_id, '') = COALESCE(?2, '')
                   AND lower(trim(title)) = ?3
                   AND deleted_at IS NULL
                 LIMIT 1",
                params![&inferred_course_id, &inferred_material_id, &norm_title],
                |r| r.get(0),
            )
            .optional()?;

        let kp_id = match existing_id {
            Some(id) => {
                tx.execute(
                    "UPDATE knowledge_point
                     SET title = ?1, summary = ?2, difficulty = ?3, importance = ?4,
                         tags_json = ?5, section_id = COALESCE(?6, section_id),
                         source_task_id = ?7, updated_at = ?8
                     WHERE id = ?9",
                    params![
                        clean_title,
                        item.summary.trim(),
                        difficulty,
                        importance,
                        tags_json,
                        inferred_section_id,
                        task_id,
                        now,
                        &id
                    ],
                )?;
                id
            }
            None => {
                let id = Uuid::now_v7().to_string();
                tx.execute(
                    "INSERT INTO knowledge_point (
                        id, course_id, material_id, section_id, title, summary,
                        difficulty, importance, tags_json, source_task_id,
                        created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                    params![
                        &id,
                        &inferred_course_id,
                        &inferred_material_id,
                        &inferred_section_id,
                        clean_title,
                        item.summary.trim(),
                        difficulty,
                        importance,
                        tags_json,
                        task_id,
                        now
                    ],
                )?;
                id
            }
        };

        for chunk_id in valid_chunk_ids {
            tx.execute(
                "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
                 VALUES (?1, ?2, 1.0)
                 ON CONFLICT(kp_id, chunk_id) DO NOTHING",
                params![&kp_id, &chunk_id],
            )?;
        }

        title_to_id.insert(norm_title, kp_id.clone());
        persisted_kps.push((kp_id, item.prerequisites.clone()));
    }

    let count = persisted_kps.len();
    for (kp_id, prereqs) in persisted_kps {
        for prereq_title in prereqs {
            let norm = prereq_title.trim().to_lowercase();
            if let Some(prereq_id) = title_to_id.get(&norm)
                && prereq_id != &kp_id
            {
                tx.execute(
                    "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
                     VALUES (?1, ?2, 1.0)
                     ON CONFLICT(kp_id, prereq_kp_id) DO NOTHING",
                    params![&kp_id, prereq_id],
                )?;
            }
        }
    }

    tx.commit()?;
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    stage: &str,
    output_type: &str,
    title: &str,
    content_md: &str,
    out_lang: &str,
    detail_tier: Option<&str>,
    scope: &ScopeContext,
) -> AppResult<String> {
    persist_document_artifact_with_addons(
        conn,
        task_id,
        skill_id,
        stage,
        output_type,
        title,
        content_md,
        out_lang,
        detail_tier,
        scope,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact_with_addons(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    stage: &str,
    output_type: &str,
    title: &str,
    content_md: &str,
    out_lang: &str,
    detail_tier: Option<&str>,
    scope: &ScopeContext,
    addon_skill_ids: Option<&[String]>,
) -> AppResult<String> {
    persist_document_artifact_with_options(
        conn,
        task_id,
        skill_id,
        stage,
        output_type,
        title,
        content_md,
        out_lang,
        detail_tier,
        scope,
        addon_skill_ids,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact_with_options(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    stage: &str,
    output_type: &str,
    title: &str,
    content_md: &str,
    out_lang: &str,
    detail_tier: Option<&str>,
    scope: &ScopeContext,
    addon_skill_ids: Option<&[String]>,
    research_project_id: Option<&str>,
    paper_id: Option<&str>,
    paper_ids: Option<&[String]>,
) -> AppResult<String> {
    let now = now_millis();
    let artifact_id = Uuid::now_v7().to_string();
    let normalized_md = if output_type == "interactive_html" {
        content_md.to_string()
    } else {
        crate::export::preprocess::normalize_knowstar_markdown(content_md)
    };
    let cited_ids = extract_citation_chunk_ids(&normalized_md);
    let mut meta = serde_json::json!({
        "citedChunkIds": cited_ids,
        "citationCount": cited_ids.len(),
    });
    if let Some(addons) = addon_skill_ids
        && !addons.is_empty()
        && let Some(obj) = meta.as_object_mut()
    {
        obj.insert("addonSkillIds".to_string(), serde_json::json!(addons));
    }
    if let Some(obj) = meta.as_object_mut() {
        if let Some(rpid) = research_project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(scope.research_project_id.as_deref())
        {
            obj.insert(
                "researchProjectId".to_string(),
                serde_json::Value::String(rpid.to_string()),
            );
        }
        if let Some(pid) = paper_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(scope.paper_id.as_deref())
        {
            obj.insert("paperId".to_string(), serde_json::Value::String(pid.to_string()));
        }
        let effective_pids: Vec<String> = paper_ids
            .map(|s| s.to_vec())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| scope.paper_ids.clone());
        if !effective_pids.is_empty() {
            obj.insert("paperIds".to_string(), serde_json::json!(effective_pids));
        }
    }
    let metadata_json = serde_json::to_string(&meta)?;

    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            &artifact_id,
            &scope.course_id,
            &scope.material_id,
            &scope.plan_id,
            task_id,
            skill_id,
            stage,
            output_type,
            title,
            &normalized_md,
            out_lang,
            detail_tier,
            metadata_json,
            now
        ],
    )?;

    let mut ord = 0i64;
    let mut seen_secs = HashSet::new();
    for sec in &scope.sections {
        for sid in &sec.section_ids {
            if sid.starts_with("__all__:") || !seen_secs.insert(sid.clone()) {
                continue;
            }
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM section WHERE id = ?1)",
                [sid],
                |r| r.get(0),
            )?;
            if exists {
                tx.execute(
                    "INSERT INTO artifact_section (artifact_id, section_id, ord)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(artifact_id, section_id) DO NOTHING",
                    params![&artifact_id, sid, ord],
                )?;
                ord += 1;
            }
        }
    }

    tx.commit()?;
    Ok(artifact_id)
}

pub fn persist_questions_from_skill(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    scope: &ScopeContext,
    payload: &QuestionsEnvelope,
) -> AppResult<usize> {
    let ids = persist_questions_from_skill_returning_ids(conn, task_id, skill_id, scope, payload)?;
    Ok(ids.len())
}

pub fn persist_questions_from_skill_returning_ids(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    scope: &ScopeContext,
    payload: &QuestionsEnvelope,
) -> AppResult<Vec<String>> {
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for questions"))?;

    let default_material_id = scope.material_id.clone().or_else(|| {
        if scope.materials.len() == 1 {
            Some(scope.materials[0].0.clone())
        } else {
            None
        }
    });
    let default_section_id = if scope.sections.len() == 1 && !scope.sections[0].is_virtual {
        Some(scope.sections[0].id.clone())
    } else {
        None
    };

    let source = match skill_id {
        "ks.preview.diagnostic-quiz" => "diagnostic",
        "ks.practice.parse-exam" => "exam_import",
        "ks.mistakes.variant" => "variant",
        _ => "ai",
    };

    let now = now_millis();
    let tx = conn.transaction()?;

    let mut material_to_course: HashMap<String, String> = HashMap::new();
    for (mid, cid, _, _, _) in &scope.materials {
        material_to_course.insert(mid.clone(), cid.clone());
    }

    let mut scope_course_ids: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_course_ids.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_course_ids.push(cid.clone());
        }
    }
    if seen_courses.insert(default_course_id.clone()) {
        scope_course_ids.push(default_course_id.clone());
    }

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut kp_to_material: HashMap<String, Option<String>> = HashMap::new();
    let mut kp_to_course: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title, kp.material_id, kp.course_id
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_course_ids {
            let rows = stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for r in rows {
                let (id, title, mat_id, kp_course_id) = r?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert_with(|| id.clone());
                kp_to_material.insert(id.clone(), mat_id);
                kp_to_course.insert(id, kp_course_id);
            }
        }
    }

    let mut inserted_ids = Vec::new();
    for item in &payload.questions {
        let stem = crate::export::preprocess::normalize_knowstar_markdown(item.stem.trim());
        if stem.trim().is_empty() {
            continue;
        }
        let kind = normalize_question_kind(&item.kind).unwrap_or("short_answer");
        let difficulty = normalize_question_difficulty(&item.difficulty).unwrap_or("basic");
        let normalized_options: Vec<String> = item
            .options
            .iter()
            .map(|o| crate::export::preprocess::normalize_knowstar_markdown(o.trim()))
            .collect();
        let options_json = serde_json::to_string(&normalized_options)?;
        let tags_json = serde_json::to_string(&item.tags)?;
        let normalized_answer =
            crate::export::preprocess::normalize_knowstar_markdown(item.answer_key.trim());
        let normalized_rubric = item
            .rubric
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);
        let normalized_explanation = item
            .explanation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);

        let (resolved_sec_id, sec_material_id) =
            match item.section_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(sid) => {
                    let mat_id: Option<String> = tx
                        .query_row(
                            "SELECT material_id FROM section WHERE id = ?1",
                            [sid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(mid) = mat_id {
                        (Some(sid.to_string()), Some(mid))
                    } else {
                        (default_section_id.clone(), None)
                    }
                }
                None => (default_section_id.clone(), None),
            };

        let mut linked_kps: Vec<String> = Vec::new();
        if let Some(ref single_kp) = item.kp_id {
            let trimmed = single_kp.trim().to_string();
            if valid_kp_ids.contains(&trimmed) && !linked_kps.contains(&trimmed) {
                linked_kps.push(trimmed);
            }
        }
        for kp in &item.kp_ids {
            let trimmed = kp.trim().to_string();
            if valid_kp_ids.contains(&trimmed) && !linked_kps.contains(&trimmed) {
                linked_kps.push(trimmed);
            }
        }
        if linked_kps.is_empty()
            && let Some(ref ktitle) = item.kp_title
            && let Some(matched) = title_to_kp.get(&ktitle.trim().to_lowercase())
        {
            linked_kps.push(matched.clone());
        }

        let resolved_material_id = default_material_id
            .clone()
            .or(sec_material_id)
            .or_else(|| {
                resolved_sec_id.as_ref().and_then(|sid| {
                    scope
                        .sections
                        .iter()
                        .find(|s| &s.id == sid)
                        .map(|s| s.material_id.clone())
                })
            })
            .or_else(|| {
                linked_kps
                    .iter()
                    .find_map(|kid| kp_to_material.get(kid).and_then(|m| m.clone()))
            });

        let resolved_course_id = scope
            .course_id
            .clone()
            .or_else(|| {
                resolved_material_id
                    .as_ref()
                    .and_then(|mid| material_to_course.get(mid).cloned())
            })
            .or_else(|| {
                linked_kps
                    .iter()
                    .find_map(|kid| kp_to_course.get(kid).cloned())
            })
            .unwrap_or_else(|| default_course_id.clone());

        let q_id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO question (
                id, course_id, material_id, section_id, source, kind, difficulty,
                stem, options_json, answer_key, rubric, explanation, tags_json,
                source_task_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
            params![
                &q_id,
                &resolved_course_id,
                &resolved_material_id,
                &resolved_sec_id,
                source,
                kind,
                difficulty,
                stem.trim(),
                options_json,
                normalized_answer.trim(),
                normalized_rubric.as_deref(),
                normalized_explanation.as_deref(),
                tags_json,
                task_id,
                now,
            ],
        )?;

        for kp_id in linked_kps {
            tx.execute(
                "INSERT INTO question_kp (question_id, kp_id, weight)
                 VALUES (?1, ?2, 1.0)
                 ON CONFLICT(question_id, kp_id) DO NOTHING",
                params![&q_id, &kp_id],
            )?;
        }

        inserted_ids.push(q_id);
    }

    tx.commit()?;
    Ok(inserted_ids)
}

pub fn persist_mistake_classification(
    conn: &mut Connection,
    scope: &ScopeContext,
    mistake_id_hint: Option<&str>,
    val: &serde_json::Value,
) -> AppResult<usize> {
    let items: Vec<MistakeClassificationItem> = if val.get("classifications").is_some() {
        let env: MistakeClassificationEnvelope = serde_json::from_value(val.clone())?;
        env.classifications
    } else {
        let single: MistakeClassificationItem = serde_json::from_value(val.clone())?;
        vec![single]
    };

    let now = now_millis();
    let tx = conn.transaction()?;

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut scope_courses: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_courses.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_courses.push(cid.clone());
        }
    }
    if let Some(ref pid) = scope.plan_id {
        let mut p_stmt = tx.prepare(
            "SELECT DISTINCT m.course_id
             FROM plan_material pm
             JOIN material m ON m.id = pm.material_id
             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL",
        )?;
        for row in p_stmt.query_map([pid], |r| r.get::<_, String>(0))? {
            let cid = row?;
            if seen_courses.insert(cid.clone()) {
                scope_courses.push(cid);
            }
        }
    }
    if scope.scope_kind == "mistake"
        && let Some(hint_mid) = mistake_id_hint.map(str::trim).filter(|s| !s.is_empty())
        && let Some(mcid) = tx
            .query_row(
                "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                [hint_mid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        && seen_courses.insert(mcid.clone())
    {
        scope_courses.push(mcid);
    }
    if !scope_courses.is_empty() {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_courses {
            for row in
                stmt.query_map([cid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (id, title) = row?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert(id);
            }
        }
    }

    let mut updated = 0usize;
    for item in items {
        let target_id = item
            .mistake_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| mistake_id_hint.map(str::trim).filter(|s| !s.is_empty()));
        let Some(mid) = target_id else {
            continue;
        };
        if scope.scope_kind == "mistake"
            && let Some(hint_mid) = mistake_id_hint.map(str::trim).filter(|s| !s.is_empty())
            && mid != hint_mid
        {
            continue;
        }
        let mistake_course_id: Option<String> = tx
            .query_row(
                "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                [mid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(mcid) = mistake_course_id else {
            continue;
        };
        if !scope_courses.is_empty() && !scope_courses.contains(&mcid) {
            continue;
        }

        let norm_type = crate::learning::mistakes::normalize_error_type(&item.error_type)
            .unwrap_or("knowledge_gap");
        let reason = item
            .error_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);
        let diag = item
            .diagnosis
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);

        let resolved_kp = item
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty() && valid_kp_ids.contains(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                item.kp_title
                    .as_deref()
                    .and_then(|t| title_to_kp.get(&t.trim().to_lowercase()).cloned())
            });

        let changed = tx.execute(
            "UPDATE mistake
             SET error_type = ?1,
                 error_reason = COALESCE(?2, error_reason),
                 diagnosis = COALESCE(?3, diagnosis),
                 kp_id = COALESCE(?4, kp_id),
                 updated_at = ?5
             WHERE id = ?6 AND course_id = ?7 AND deleted_at IS NULL",
            params![norm_type, reason, diag, resolved_kp, now, mid, mcid],
        )?;
        if changed > 0 {
            updated += 1;
        }
    }

    tx.commit()?;
    Ok(updated)
}

pub fn persist_flashcards_from_skill(
    conn: &mut Connection,
    task_id: &str,
    scope: &ScopeContext,
    out_lang: &str,
    payload: &FlashcardsEnvelope,
) -> AppResult<usize> {
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for flashcards"))?;

    let now = now_millis();
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let tx = conn.transaction()?;

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut kp_to_course: HashMap<String, String> = HashMap::new();

    let mut scope_courses: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_courses.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_courses.push(cid.clone());
        }
    }
    if seen_courses.insert(default_course_id.clone()) {
        scope_courses.push(default_course_id.clone());
    }

    {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title, kp.course_id
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_courses {
            for row in stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (id, title, kcid) = row?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert_with(|| id.clone());
                kp_to_course.insert(id, kcid);
            }
        }
    }

    let mut inserted = 0usize;
    for item in &payload.flashcards {
        let front = crate::export::preprocess::normalize_knowstar_markdown(item.front.trim());
        let back_base = crate::export::preprocess::normalize_knowstar_markdown(item.back.trim());
        if front.trim().is_empty() || back_base.trim().is_empty() {
            continue;
        }

        let mut back = back_base;
        if let Some(ref hint) = item.hint
            && !hint.trim().is_empty()
        {
            let norm_hint = crate::export::preprocess::normalize_knowstar_markdown(hint.trim());
            back.push_str(&format!(
                "\n\n> **{}**: {}",
                if is_zh { "提示" } else { "Hint" },
                norm_hint.trim()
            ));
        }

        let allowed_fc_mats: HashSet<&str> =
            scope.materials.iter().map(|m| m.0.as_str()).collect();
        let mut cite_tokens = Vec::new();
        for raw_cid in &item.citations {
            let cid = raw_cid.trim();
            if cid.is_empty() {
                continue;
            }
            if let Ok(Some((page, mid, kcid))) = tx
                .query_row(
                    "SELECT c.page_start, c.material_id, m.course_id
                     FROM chunk c
                     JOIN material m ON m.id = c.material_id
                     WHERE c.id = ?1 AND m.deleted_at IS NULL",
                    [cid],
                    |r| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                )
                .optional()
            {
                let in_scope = if !allowed_fc_mats.is_empty() {
                    allowed_fc_mats.contains(mid.as_str())
                } else {
                    scope_courses.contains(&kcid)
                };
                if in_scope {
                    cite_tokens.push(format!("[[cite:{cid}|p.{}]]", page.max(1)));
                }
            }
        }
        if !cite_tokens.is_empty() {
            back.push_str(&format!(
                "\n\n{}: {}",
                if is_zh { "依据" } else { "Sources" },
                cite_tokens.join(" ")
            ));
        }

        let resolved_kp_id = item
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty() && valid_kp_ids.contains(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                item.kp_title
                    .as_deref()
                    .and_then(|t| title_to_kp.get(&t.trim().to_lowercase()).cloned())
            });

        let resolved_course_id = resolved_kp_id
            .as_ref()
            .and_then(|kid| kp_to_course.get(kid).cloned())
            .unwrap_or_else(|| default_course_id.clone());

        let mut tags: Vec<String> = item
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if tags.is_empty() {
            tags.push("review".to_string());
        }
        let tags_json = serde_json::to_string(&tags)?;

        let fc_id = Uuid::now_v7().to_string();
        let rc_id = Uuid::now_v7().to_string();

        tx.execute(
            "INSERT INTO flashcard (
                id, course_id, kp_id, front, back, tags_json, source_task_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                &fc_id,
                &resolved_course_id,
                &resolved_kp_id,
                front,
                &back,
                &tags_json,
                task_id,
                now,
            ],
        )?;

        tx.execute(
            "INSERT INTO review_card (
                id, course_id, flashcard_id, kp_id, front, back,
                state, reps, lapses, stability, difficulty, due_at, last_review_at,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'new', 0, 0, 0.0, 0.0, ?7, NULL, ?7, ?7)",
            params![
                &rc_id,
                &resolved_course_id,
                &fc_id,
                &resolved_kp_id,
                front,
                &back,
                now,
            ],
        )?;

        inserted += 1;
    }

    tx.commit()?;
    Ok(inserted)
}
