//! Business evidence is independent of study minutes and profile capture.
//! Compare dated observations only. Existing mastery is a current assessment,
//! never a reconstructed score for the beginning or end of an earlier period.
use super::{
    settings,
    stats::calendar::{self, Calendar},
    types::{GrowthRow, StudyFilter},
};
use crate::error::AppResult;
use crate::learning::{mastery::compute_kp_mastery_for_ids, review::ACTIVE_CARD_MATERIAL_SQL};
use chrono::Days;
use rusqlite::{Connection, params};
use std::{cmp::Reverse, collections::BTreeMap};

#[cfg(test)]
mod tests;

const TOPIC_LIMIT: usize = 100;

/// All course totals precede up to 100 topics ranked by current activity,
/// then prior activity. Course means include every assessed topic in scope.
pub fn growth(c: &Connection, filter: &StudyFilter, now: i64) -> AppResult<Vec<GrowthRow>> {
    let zone = settings::timezone(c)?;
    let range = Calendar::for_filter(zone, filter)?;
    let last = range.last.min(calendar::today(zone, now)?);
    if last < range.first {
        return Ok(Vec::new());
    }
    let days = (last - range.first).num_days() as u64 + 1;
    let previous = Calendar::new(
        zone,
        range.first - Days::new(days),
        range.first - Days::new(1),
    )?;
    let sql = format!(
        include_str!("growth/counts.sql"),
        ACTIVE_CARD_MATERIAL_SQL = ACTIVE_CARD_MATERIAL_SQL
    );
    let mut stmt = c.prepare(&sql)?;
    let values = params![
        filter.course_id,
        previous.start(),
        range.start(),
        range.end().min(now.saturating_add(1)),
        now
    ];
    let rows = stmt.query_map(values, |row| {
        Ok((
            GrowthRow {
                course_id: row.get(0)?,
                course_title: row.get(1)?,
                kp_id: row.get(2)?,
                kp_title: row.get(3)?,
                mastery: None,
                evidence: row.get(5)?,
                previous_evidence: row.get(6)?,
                mistakes: row.get(7)?,
                previous_mistakes: row.get(8)?,
                reviews: row.get(9)?,
                previous_reviews: row.get(10)?,
            },
            row.get::<_, bool>(4)?,
        ))
    })?;

    let mut courses = Vec::new();
    let mut topics = Vec::new();
    let mut assessed = Vec::new();
    for row in rows {
        let (entry, has_assessment) = row?;
        if let Some(id) = &entry.kp_id {
            if has_assessment {
                assessed.push(id.clone());
            }
            topics.push(entry);
        } else {
            courses.push(entry);
        }
    }
    let scores = compute_kp_mastery_for_ids(c, &assessed, now)?;
    let mut means = BTreeMap::new();
    for topic in &mut topics {
        if let Some(score) = topic.kp_id.as_ref().and_then(|id| scores.get(id)) {
            topic.mastery = Some(score.mastery_score);
            let (sum, n) = means.entry(topic.course_id.clone()).or_insert((0.0, 0));
            *sum += score.mastery_score;
            *n += 1;
        }
    }
    for course in &mut courses {
        if let Some(&(sum, n)) = means.get(&course.course_id) {
            course.mastery = Some(sum / f64::from(n));
        }
    }
    let rank = |row: &GrowthRow| {
        Reverse((
            row.evidence + row.mistakes + row.reviews,
            row.previous_evidence + row.previous_mistakes + row.previous_reviews,
        ))
    };
    // Stable sorting preserves the query's deterministic ID tie break.
    courses.sort_by_key(rank);
    topics.sort_by_key(rank);
    courses.extend(topics.into_iter().take(TOPIC_LIMIT));
    Ok(courses)
}
