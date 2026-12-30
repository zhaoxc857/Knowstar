//! Private preferences are the only new persistent state. Progress and badges
//! are re-derived from the selected facts, so a correction also revokes credit.
use super::{
    settings,
    stats::{self, calendar},
    types::{GoalProgress, GoalSettings, StudyFilter, StudySummary},
};
use crate::error::{AppError, AppResult};
use chrono::{Datelike, Days};
use rusqlite::{Connection, OptionalExtension, params};

#[cfg(test)]
mod tests;

const PREFS: &str = "learning_activity.goals.v1";

fn validate(input: &GoalSettings) -> AppResult<()> {
    if !(5..=7 * 24 * 60).contains(&input.weekly_minutes) || !(1..=7).contains(&input.weekly_days) {
        return Err(AppError::new("study_invalid", "Invalid weekly study goal"));
    }
    Ok(())
}

pub fn get(c: &Connection) -> AppResult<GoalSettings> {
    let raw: Option<String> = c
        .query_row("SELECT value FROM kv WHERE key=?1", [PREFS], |r| r.get(0))
        .optional()?;
    let Some(raw) = raw else {
        return Ok(GoalSettings {
            enabled: false,
            weekly_minutes: 150,
            weekly_days: 3,
            achievements: false,
        });
    };
    let prefs = serde_json::from_str(&raw)
        .map_err(|_| AppError::new("study_invalid", "Invalid goal settings"))?;
    validate(&prefs)?;
    Ok(prefs)
}

pub fn save(c: &Connection, input: &GoalSettings, now: i64) -> AppResult<GoalSettings> {
    validate(input)?;
    c.execute(
        "INSERT INTO kv(key,value,updated_at) VALUES(?1,?2,?3)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
        params![PREFS, serde_json::to_string(input)?, now],
    )?;
    Ok(input.clone())
}

fn badges(summary: &StudySummary) -> Vec<String> {
    [
        ("first_day", summary.learning_days >= 1),
        ("five_days", summary.learning_days >= 5),
        ("review_ten", summary.reviews >= 10),
        ("practice_ten", summary.attempts >= 10),
        ("focus_five", summary.focuses >= 5),
        ("ten_hours", summary.effective_ms >= 10 * 3_600_000),
    ]
    .into_iter()
    .filter(|(_, earned)| *earned)
    .map(|(key, _)| key.to_owned())
    .collect()
}

pub fn progress(c: &Connection, filter: &StudyFilter, now: i64) -> AppResult<GoalProgress> {
    let prefs = get(c)?;
    let zone = settings::timezone(c)?;
    let range = calendar::Calendar::for_filter(zone, filter)?;
    let today = calendar::today(zone, now)?;
    let through = range.last.min(today);
    let monday = through - Days::new(u64::from(through.weekday().num_days_from_monday()));
    let mut result = GoalProgress {
        week_start: monday.to_string(),
        week_end: (monday + Days::new(6)).to_string(),
        ..Default::default()
    };
    if range.first > today {
        return Ok(result);
    }
    if prefs.achievements {
        let period = stats::summary(c, filter, now)?;
        result.badges = badges(&period);
        // Use the same day ledger for both views when it covers the whole week.
        if prefs.enabled && range.first <= monday {
            for day in period
                .days
                .iter()
                .skip((monday - range.first).num_days() as usize)
                .take((through - monday).num_days() as usize + 1)
            {
                result.effective_ms += day.effective_ms;
                result.learning_days += i64::from(stats::counts(day));
            }
            return Ok(result);
        }
    }
    if prefs.enabled {
        // A selected month or year can start midweek. Include preceding days
        // of that week in the goal only, never in the period achievements.
        let week = StudyFilter {
            from: Some(result.week_start.clone()),
            to: Some(through.to_string()),
            course_id: filter.course_id.clone(),
        };
        let summary = stats::summary(c, &week, now)?;
        result.effective_ms = summary.effective_ms;
        result.learning_days = summary.learning_days;
    }
    Ok(result)
}
