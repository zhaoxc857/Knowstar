//! Derived on demand in a workspace transaction. One ledger drives the
//! calendar, course totals, detail drawer and export. UTC milliseconds stay
//! integral throughout, including sub-second heartbeats and DST transitions.
use super::{
    settings,
    types::{self, *},
};
use crate::error::{AppError, AppResult};
use calendar::Calendar;
use chrono::{Days, NaiveDate};
use chrono_tz::Tz;
use ledger::{Ledger, selected};
use rusqlite::{Connection, params};
use std::collections::HashSet;

pub(crate) mod calendar;
mod courses;
mod ledger;
mod manual;
mod sweep;
#[cfg(test)]
mod tests;

pub use ledger::records;
pub use manual::{clear, delete, preview, save};

fn invalid() -> AppError {
    AppError::new("study_invalid", "")
}

pub(crate) fn counts(day: &StudyDay) -> bool {
    day.effective_ms >= 300_000 || day.activity_count > 0
}

fn measure(range: &Calendar, ledger: &Ledger, filter: &StudyFilter, now: i64) -> Vec<StudyDay> {
    let mut days: Vec<_> = range
        .first
        .iter_days()
        .take(range.edges.len() - 1)
        .map(|day| StudyDay {
            day: day.to_string(),
            ..Default::default()
        })
        .collect();
    for &(index, start, end) in &ledger.slices {
        let r = &ledger.rows[index].record;
        if !selected(filter, r.course_id.as_deref()) {
            continue;
        }
        range.split(start, end, |i, ms| {
            days[i].effective_ms += ms;
            if r.source == "user_reported" {
                days[i].manual_exclusive_ms += ms;
            } else {
                days[i].auto_ms += ms;
            }
        });
    }
    for entry in &ledger.rows {
        let r = &entry.record;
        if !selected(filter, r.course_id.as_deref()) {
            continue;
        }
        if r.record_type == "event" {
            let i = range.edges.partition_point(|&t| t <= r.start_ms) - 1;
            days[i].activity_count += 1;
        } else if r.source == "user_reported" {
            range.split(r.start_ms, r.end_ms.min(now), |i, ms| {
                days[i].has_manual = true;
                days[i].manual_raw_ms += ms;
            });
        }
    }
    days
}

fn coverage(db: &Connection, range: &Calendar, now: i64, days: &mut [StudyDay]) -> AppResult<()> {
    let mut stmt = db.prepare(
        "SELECT start_ms,coalesce(end_ms,?3) FROM study_coverage
      WHERE start_ms<?2 AND (end_ms IS NULL OR end_ms>?1) ORDER BY start_ms",
    )?;
    let until = now.saturating_add(1);
    let mut covered = vec![0; days.len()];
    let mut cursor = range.start();
    for row in stmt.query_map(params![range.start(), range.end(), until], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (start, end) = row?;
        range.split(start.max(cursor), end.min(until), |i, ms| covered[i] += ms);
        cursor = cursor.max(end);
    }
    for (i, day) in days.iter_mut().enumerate() {
        let elapsed = range.edges[i + 1].min(until) - range.edges[i];
        day.coverage = if range.edges[i] > now {
            "future"
        } else if elapsed > 0 && covered[i] == elapsed {
            "known"
        } else if covered[i] > 0 || day.has_manual || day.effective_ms > 0 || day.activity_count > 0
        {
            "partial"
        } else {
            "unrecorded"
        }
        .into();
        day.time_level = sweep::duration_level(day.effective_ms);
        day.activity_level = sweep::activity_level(day.activity_count);
    }
    Ok(())
}

// Load earlier history only if the streak reaches the first visible date.
// Yesterday's grace applies to the current day, never a past year-end.
fn streak(
    db: &Connection,
    zone: Tz,
    range: &Calendar,
    days: &[StudyDay],
    filter: &StudyFilter,
    now: i64,
    today: NaiveDate,
) -> AppResult<(i64, String)> {
    let mut end = range.last.min(today);
    if end < range.first {
        return Ok((0, range.last.to_string()));
    }
    let mut n = (end - range.first).num_days() as usize + 1;
    if end == today && !counts(&days[n - 1]) {
        n -= 1;
        end = end.pred_opt().ok_or_else(invalid)?;
    }
    let mut length = days[..n].iter().rev().take_while(|d| counts(d)).count();
    let mut first = range.first;
    if length == n {
        let floor = NaiveDate::from_ymd_opt(1900, 1, 1).ok_or_else(invalid)?;
        while first > floor {
            let prev = Calendar::new(
                zone,
                (first - Days::new(366)).max(floor),
                first.pred_opt().ok_or_else(invalid)?,
            )?;
            let data = ledger::load(db, &prev, now, false)?;
            let earlier = measure(&prev, &data, filter, now);
            let extra = earlier.iter().rev().take_while(|d| counts(d)).count();
            length += extra;
            if extra < earlier.len() {
                break;
            }
            first = prev.first;
        }
    }
    Ok((length as i64, end.to_string()))
}

pub fn summary(db: &Connection, filter: &StudyFilter, now: i64) -> AppResult<StudySummary> {
    let zone = settings::timezone(db)?;
    let range = Calendar::for_filter(zone, filter)?;
    let today = calendar::today(zone, now)?;
    let data = ledger::load(db, &range, now, false)?;
    let mut days = measure(&range, &data, filter, now);
    coverage(db, &range, now, &mut days)?;
    let (streak, streak_end) = streak(db, zone, &range, &days, filter, now, today)?;
    let mut summary = StudySummary {
        timezone: zone.name().to_owned(),
        today: today.to_string(),
        effective_ms: days.iter().map(|d| d.effective_ms).sum(),
        activity_count: days.iter().map(|d| d.activity_count).sum(),
        learning_days: days.iter().filter(|d| counts(d)).count() as i64,
        days,
        streak,
        streak_end,
        metric_version: 1,
        artifacts: courses::artifacts(db, filter, &range, now)?,
        ..Default::default()
    };
    let mut catalog = courses::catalog(db, filter, now)?;
    let (mut notes, mut attempts, mut reviews, mut focuses) = (
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
        HashSet::new(),
    );
    for entry in &data.rows {
        let r = &entry.record;
        let course = catalog
            .entry(r.course_id.clone())
            .or_insert_with(|| StudyCourse {
                course_id: r.course_id.clone(),
                title: r.course_title.clone().unwrap_or_default(),
                deleted: true,
                ..Default::default()
            });
        if !selected(filter, r.course_id.as_deref()) {
            continue;
        }
        course.effective_ms += r.effective_ms;
        if let (Some(entity), Some(occurrence)) = (&r.entity_id, &entry.occurrence) {
            course.activity_count += 1;
            match r.kind.as_str() {
                "note" => {
                    notes.insert(entity);
                }
                "practice" => {
                    attempts.insert(occurrence);
                }
                "review" => {
                    reviews.insert(occurrence);
                }
                "focus" => {
                    focuses.insert(entity);
                }
                _ => (),
            }
        }
    }
    summary.notes = notes.len() as i64;
    summary.attempts = attempts.len() as i64;
    summary.reviews = reviews.len() as i64;
    summary.focuses = focuses.len() as i64;
    summary.courses = catalog.into_values().collect();
    summary.courses.sort_by(|a, b| {
        b.effective_ms
            .cmp(&a.effective_ms)
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(summary)
}
