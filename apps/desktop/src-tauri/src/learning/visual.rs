//! Local picture recall. Generic reviews never confer independent visual credit.
//! Validation runs again when revealing and rating, including after an app restart.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::review::{FlashcardView, insert_card_pair};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardPageSource {
    pub page: i32,
    pub source_hash: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct FigureRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl FigureRect {
    fn validate(&self, min: f64) -> AppResult<()> {
        if !(self.x >= 0.0
            && self.y >= 0.0
            && self.width >= min
            && self.height >= min
            && self.x + self.width <= 1.000001
            && self.y + self.height <= 1.000001)
        {
            return Err(AppError::invalid_input("Invalid image region"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FigureCardInput {
    material_id: String,
    source: CardPageSource,
    crop: FigureRect,
    masks: Vec<FigureRect>,
    answers: Vec<String>,
    pub png_base64: String,
}

fn source_course(db: &Connection, material: &str, source: &CardPageSource) -> AppResult<String> {
    db.query_row(
        "SELECT m.course_id FROM material m JOIN course c ON c.id=m.course_id
         WHERE m.id=?1 AND m.sha256=?2 AND m.sha256<>'' AND ?3 BETWEEN 1 AND m.page_count
           AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2",
        params![material, source.source_hash, source.page],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| AppError::invalid_input("Page unavailable or material changed"))
}

pub(super) fn link_page(
    tx: &Transaction<'_>,
    card: &str,
    material: &str,
    source: &CardPageSource,
) -> AppResult<()> {
    source_course(tx, material, source)?;
    tx.execute(
        "INSERT INTO flashcard_page(flashcard_id,material_id,source_hash,page) VALUES (?1,?2,?3,?4)",
        params![card, material, source.source_hash, source.page],
    )?;
    Ok(())
}

fn image_id(material: &str, source: &CardPageSource, crop: &str, png: &[u8]) -> AppResult<String> {
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&(
        material,
        &source.source_hash,
        source.page,
        crop,
    ))?);
    digest.update(png);
    Ok(format!("{:x}", digest.finalize()))
}

pub fn create_cards(
    db: &mut Connection,
    input: FigureCardInput,
    png: Vec<u8>,
) -> AppResult<Vec<String>> {
    input.crop.validate(0.000001)?;
    if !(1..=20).contains(&input.masks.len()) || input.masks.len() != input.answers.len() {
        return Err(AppError::invalid_input(
            "Expected 1–20 masks with matching answers",
        ));
    }
    let source = &input.source;
    let mid = &input.material_id;
    let crop = serde_json::to_string(&input.crop)?;
    let capture_id = image_id(mid, source, &crop, &png)?;
    let tx = db.transaction()?;
    let course = source_course(&tx, mid, source)?;
    tx.execute(
        "INSERT OR IGNORE INTO figure_capture (id,crop_json,png) VALUES(?1,?2,?3)",
        params![capture_id, crop, png],
    )?;
    let mut ids = Vec::new();
    for (index, (mask, answer)) in input.masks.iter().zip(&input.answers).enumerate() {
        mask.validate(0.01)?;
        let answer = answer.trim();
        if answer.chars().count() > 300 {
            return Err(AppError::invalid_input("Answer exceeds 300 characters"));
        }
        let mask = serde_json::to_string(mask)?;
        // Stable for the same capture and target, even when the author renumbers
        // masks. Changing the key creates a distinct review history.
        let existing: Option<String> = tx.query_row(
            "SELECT rc.id FROM figure_card v JOIN review_card rc ON rc.flashcard_id=v.flashcard_id
             JOIN flashcard fc ON fc.id=v.flashcard_id
             WHERE v.capture_id=?1 AND v.mask_json=?2 AND v.answer=?3
               AND fc.deleted_at IS NULL AND rc.deleted_at IS NULL",
            params![capture_id, mask, answer], |r| r.get(0),
        ).optional()?;
        if let Some(id) = existing {
            if !ids.contains(&id) {
                ids.push(id);
            }
            continue;
        }
        let now = now_millis();
        let card = FlashcardView {
            id: Uuid::now_v7().to_string(),
            visual: true,
            course_id: course.clone(),
            kp_id: None,
            kp_title: None,
            front: format!("P.{} · #{}", source.page, index + 1),
            back: format!("P.{}", source.page),
            tags: vec!["image-occlusion".to_string()],
            source_task_id: None,
            created_at: now,
            updated_at: now,
        };
        let id = insert_card_pair(&tx, &card, Some(mid))?;
        link_page(&tx, &card.id, mid, source)?;
        tx.execute(
            "INSERT INTO figure_card(flashcard_id,capture_id,mask_json,answer) VALUES(?1,?2,?3,?4)",
            params![card.id, capture_id, mask, answer],
        )?;
        ids.push(id);
    }
    tx.commit()?;
    Ok(ids)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FigurePrompt {
    material_id: String,
    material_title: String,
    page: i32,
    rep: i64,
    mask: FigureRect,
    png_base64: String,
    has_answer: bool,
    independent_count: i64,
    previous: Option<FigureReveal>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FigureReveal {
    attempt_id: String,
    response: String,
    answer: String,
    outcome: String,
}

struct CheckedFigure {
    material_id: String,
    material_title: String,
    page: i32,
    rep: i64,
    mask: FigureRect,
    png: Vec<u8>,
    answer: String,
}

fn checked(db: &Connection, card: &str) -> AppResult<CheckedFigure> {
    let missing = || AppError::invalid_input("Image or page changed. Review is unavailable.");
    let (mid, title, source, rep, png, expected, crop_json, mask_json, answer) = db.query_row(
        "SELECT m.id, m.title, m.sha256, p.page, rc.reps, img.png, img.id, img.crop_json, v.mask_json, v.answer
         FROM review_card rc JOIN flashcard fc ON fc.id=rc.flashcard_id
         JOIN flashcard_page p ON p.flashcard_id=fc.id
         JOIN material m ON m.id=fc.material_id AND m.id=p.material_id AND fc.course_id=m.course_id
         JOIN course c ON c.id=m.course_id AND c.id=rc.course_id
         JOIN figure_card v ON v.flashcard_id=fc.id JOIN figure_capture img ON img.id=v.capture_id
         WHERE rc.id=?1 AND rc.deleted_at IS NULL AND fc.deleted_at IS NULL AND m.deleted_at IS NULL
           AND c.deleted_at IS NULL AND c.is_implicit<>2 AND m.sha256=p.source_hash
           AND p.page BETWEEN 1 AND m.page_count AND length(img.png) BETWEEN 1 AND 5242880",
        [card], |r| Ok((r.get::<_,String>(0)?,r.get(1)?,CardPageSource{source_hash:r.get(2)?,page:r.get(3)?},
            r.get(4)?,r.get::<_,Vec<u8>>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get(9)?)),
    ).optional()?.ok_or_else(missing)?;
    if image_id(&mid, &source, &crop_json, &png)? != expected {
        return Err(missing());
    }
    let mask: FigureRect = serde_json::from_str(&mask_json)?;
    mask.validate(0.01)?;
    Ok(CheckedFigure {
        material_id: mid,
        material_title: title,
        page: source.page,
        rep,
        mask,
        png,
        answer,
    })
}

fn previous(db: &Connection, card: &str, f: &CheckedFigure) -> AppResult<Option<FigureReveal>> {
    Ok(db
        .query_row(
            "SELECT id,response,outcome FROM figure_attempt WHERE card_id=?1 AND rep=?2",
            params![card, f.rep],
            |r| {
                Ok(FigureReveal {
                    attempt_id: r.get(0)?,
                    response: r.get(1)?,
                    outcome: r.get(2)?,
                    answer: f.answer.clone(),
                })
            },
        )
        .optional()?)
}

pub fn prompt(db: &Connection, card: &str) -> AppResult<FigurePrompt> {
    let f = checked(db, card)?;
    let previous = previous(db, card, &f)?;
    let independent_count = db.query_row(
        "SELECT count(*) FROM figure_attempt WHERE card_id=?1 AND outcome='independent' AND rep<?2",
        params![card, f.rep],
        |r| r.get(0),
    )?;
    Ok(FigurePrompt {
        material_id: f.material_id,
        material_title: f.material_title,
        page: f.page,
        rep: f.rep,
        mask: f.mask,
        png_base64: STANDARD.encode(f.png),
        has_answer: !f.answer.is_empty(),
        independent_count,
        previous,
    })
}

pub fn reveal(
    db: &mut Connection,
    card: &str,
    rep: i64,
    response: &str,
    assisted: bool,
) -> AppResult<FigureReveal> {
    let tx = db.transaction()?;
    let f = checked(&tx, card)?;
    if f.rep != rep || response.chars().count() > 300 {
        return Err(AppError::invalid_input("Stale card or oversized response"));
    }
    if let Some(first) = previous(&tx, card, &f)? {
        return Ok(first);
    }
    let response = response.trim();
    // Exact agreement with an author-supplied key is a local recall signal
    // only. Never infer a wrong answer, topic mastery, or an exam result.
    let outcome = if assisted || response.is_empty() {
        "assisted"
    } else if !f.answer.is_empty() && response == f.answer {
        "independent"
    } else {
        "ungraded"
    };
    let id = Uuid::now_v7().to_string();
    tx.execute("INSERT INTO figure_attempt(id,card_id,rep,response,outcome,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id,card,rep,response,outcome,now_millis()])?;
    tx.commit()?;
    Ok(FigureReveal {
        attempt_id: id,
        response: response.into(),
        answer: f.answer,
        outcome: outcome.into(),
    })
}

pub(super) fn validate_rating(
    tx: &Transaction<'_>,
    card: &str,
    attempt: Option<&str>,
) -> AppResult<()> {
    let f = checked(tx, card)?;
    let current = previous(tx, card, &f)?;
    if current.is_none() || current.as_ref().map(|a| a.attempt_id.as_str()) != attempt {
        return Err(AppError::invalid_input(
            "Review the original figure before rating",
        ));
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageLink {
    kind: String,
    id: String,
    page: i32,
    end: i32,
    title: String,
    detail: String,
}

pub fn links(db: &Connection, material: &str, hash: &str) -> AppResult<Vec<PageLink>> {
    // Only direct page anchors, or the exact source chunks of a mistake's
    // topic. Do not label an entire course / section as the origin.
    let mut stmt=db.prepare(
        "WITH doc AS (SELECT m.* FROM material m JOIN course c ON c.id=m.course_id
          WHERE m.id=?1 AND m.sha256=?2 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2)
         SELECT CASE WHEN v.flashcard_id IS NULL THEN 'card' ELSE 'figure' END AS kind,
                rc.id, p.page,p.page,fc.front,fc.back
         FROM doc d JOIN flashcard_page p ON p.material_id=d.id AND p.source_hash=d.sha256
         JOIN flashcard fc ON fc.id=p.flashcard_id AND fc.material_id=d.id AND fc.course_id=d.course_id
         JOIN review_card rc ON rc.flashcard_id=fc.id AND rc.course_id=d.course_id
         LEFT JOIN figure_card v ON v.flashcard_id=fc.id
         WHERE fc.deleted_at IS NULL AND rc.deleted_at IS NULL AND p.page<=d.page_count
         UNION
         SELECT 'mistake',m.id,ch.page_start,ch.page_end,m.stem,COALESCE(m.diagnosis,m.error_reason,m.notes,'')
         FROM doc d JOIN chunk ch ON ch.material_id=d.id
         JOIN knowledge_point_chunk kpc ON kpc.chunk_id=ch.id
         JOIN knowledge_point kp ON kp.id=kpc.kp_id AND kp.course_id=d.course_id
         JOIN mistake m ON m.kp_id=kp.id AND m.course_id=d.course_id
         LEFT JOIN question q ON q.id=m.question_id
         WHERE kp.deleted_at IS NULL AND (kp.material_id IS NULL OR kp.material_id=d.id)
           AND m.deleted_at IS NULL AND m.status<>'resolved' AND q.deleted_at IS NULL
           AND (q.material_id IS NULL OR q.material_id=d.id) AND ch.page_start>0 AND ch.page_end<=d.page_count"
    )?;
    let rows = stmt.query_map(params![material, hash], |r| {
        Ok(PageLink {
            kind: r.get(0)?,
            id: r.get(1)?,
            page: r.get(2)?,
            end: r.get(3)?,
            title: r.get(4)?,
            detail: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests;
