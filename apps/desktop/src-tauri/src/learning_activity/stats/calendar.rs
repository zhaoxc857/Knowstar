use super::{StudyFilter, invalid};
use crate::error::{AppError, AppResult};
use chrono::{DateTime, Datelike, LocalResult, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::{GapInfo, Tz};

pub(crate) fn date(raw: &str) -> AppResult<NaiveDate> {
    let day = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| invalid())?;
    if !(1900..=9999).contains(&day.year()) || day.to_string() != raw {
        return Err(invalid());
    }
    Ok(day)
}

pub(crate) fn today(zone: Tz, now: i64) -> AppResult<NaiveDate> {
    DateTime::from_timestamp_millis(now)
        .map(|d| d.with_timezone(&zone).date_naive())
        .ok_or_else(invalid)
}

// A day can start after 00:00, repeat its first hour, or be skipped entirely.
// Midnight boundaries use the first real instant at or after the civil date.
fn boundary(zone: Tz, day: NaiveDate) -> AppResult<i64> {
    let start = day.and_time(NaiveTime::MIN);
    zone.from_local_datetime(&start)
        .earliest()
        .or_else(|| GapInfo::new(&start, &zone)?.end)
        .map(|v| v.timestamp_millis())
        .ok_or_else(invalid)
}

pub(super) fn local_ms(zone: Tz, day: NaiveDate, clock: &str, end: bool) -> AppResult<i64> {
    if end && clock == "24:00" {
        return boundary(zone, day.succ_opt().ok_or_else(invalid)?);
    }
    let time = NaiveTime::parse_from_str(clock, "%H:%M").map_err(|_| invalid())?;
    if time.format("%H:%M").to_string() != clock {
        return Err(invalid());
    }
    match zone.from_local_datetime(&day.and_time(time)) {
        LocalResult::Single(at) => Ok(at.timestamp_millis()),
        LocalResult::None => Err(AppError::new("study_time_missing", "")),
        LocalResult::Ambiguous(..) => Err(AppError::new("study_time_ambiguous", "")),
    }
}

pub(crate) struct Calendar {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub edges: Vec<i64>,
}

impl Calendar {
    pub fn for_filter(zone: Tz, filter: &StudyFilter) -> AppResult<Self> {
        let first = date(filter.from.as_deref().ok_or_else(invalid)?)?;
        let last = date(filter.to.as_deref().ok_or_else(invalid)?)?;
        Self::new(zone, first, last)
    }

    pub fn new(zone: Tz, first: NaiveDate, last: NaiveDate) -> AppResult<Self> {
        let count = (last - first).num_days() + 1;
        if !(1..=366).contains(&count) {
            return Err(invalid());
        }
        let edges = first
            .iter_days()
            .take(count as usize + 1)
            .map(|d| boundary(zone, d))
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self { first, last, edges })
    }

    pub fn start(&self) -> i64 {
        self.edges[0]
    }
    pub fn end(&self) -> i64 {
        self.edges[self.edges.len() - 1]
    }

    pub fn split(&self, start: i64, end: i64, mut visit: impl FnMut(usize, i64)) {
        let mut i = self
            .edges
            .partition_point(|&t| t <= start)
            .saturating_sub(1);
        while i + 1 < self.edges.len() && self.edges[i] < end {
            let ms = end.min(self.edges[i + 1]) - start.max(self.edges[i]);
            if ms > 0 {
                visit(i, ms);
            }
            i += 1;
        }
    }
}

/// The editor accepts a single civil date and two minute-precision clocks.
/// A reporting-zone change can make that representation lossy. Check the
/// original UTC endpoints before accepting even a note-only edit.
pub(super) fn editable(zone: Tz, start: i64, end: i64) -> AppResult<bool> {
    let from = DateTime::from_timestamp_millis(start)
        .ok_or_else(invalid)?
        .with_timezone(&zone);
    let to = DateTime::from_timestamp_millis(end)
        .ok_or_else(invalid)?
        .with_timezone(&zone);
    let day = from.date_naive();
    if local_ms(zone, day, &from.format("%H:%M").to_string(), false).ok() != Some(start) {
        return Ok(false);
    }
    if to.date_naive() != day {
        return Ok(local_ms(zone, day, "24:00", true)? == end);
    }
    Ok(to.time() > from.time()
        && local_ms(zone, day, &to.format("%H:%M").to_string(), true).ok() == Some(end))
}
