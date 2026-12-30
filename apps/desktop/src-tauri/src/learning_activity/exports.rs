//! Explicit allowlist shared by CSV and JSON. Never serialize an entity, a
//! profile, the raw IPC request, an avatar, or a workspace path.
use super::{settings, stats, types::StudyFilter};
use crate::error::{AppError, AppResult};
use chrono::DateTime;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{io::Write, path::Path};
use tempfile::NamedTempFile;

fn cell(s: &str) -> String {
    let prefix = if s
        .trim_start()
        .starts_with(['=', '-', '+', '@', '＝', '＋', '－', '＠'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", s.replace('"', "\"\""))
}

pub(super) fn destination(root: &Path, path: &Path, format: &str) -> AppResult<NamedTempFile> {
    let bad = || AppError::invalid_input("Choose a matching local file outside the workspace");
    let parent = path.parent().ok_or_else(bad)?.canonicalize()?;
    if !path.is_absolute()
        || !matches!(format, "csv" | "json" | "png" | "html")
        || parent.starts_with(root.canonicalize()?)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(format))
        || std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_file())
        || parent.to_string_lossy().starts_with(r"\\?\UNC\")
    {
        return Err(bad());
    }
    Ok(NamedTempFile::new_in(parent)?)
}

pub fn write(
    c: &Connection,
    root: &Path,
    path: &Path,
    filter: &StudyFilter,
    format: &str,
    notes: bool,
    now: i64,
) -> AppResult<()> {
    let bad = || AppError::invalid_input("Invalid study export");
    if !matches!(format, "csv" | "json") {
        return Err(bad());
    }
    let mut out = destination(root, path, format)?;
    let tz = settings::timezone(c)?;
    let mut summary = stats::summary(c, filter, now)?;
    summary.courses.retain(|course| {
        filter
            .course_id
            .as_deref()
            .is_none_or(|id| id == course.course_id.as_deref().unwrap_or_default())
    });
    let records = stats::records(c, filter, 0, 100_001, now)?;
    if records.len() > 100_000 {
        return Err(AppError::new(
            "study_invalid",
            "Choose a smaller date range",
        ));
    }
    let local = |ms| {
        DateTime::from_timestamp_millis(ms)
            .map(|t| t.with_timezone(&tz).to_rfc3339())
            .ok_or_else(bad)
    };

    let csv = format == "csv";
    if csv {
        write!(
            out,
            "\u{feff}type,localStart,localEnd,timezone,course,kind,source,effectiveMs,minutes,activityCount,coverage"
        )?;
        if notes {
            write!(out, ",note")?;
        }
        writeln!(out)?;
        for day in &summary.days {
            writeln!(
                out,
                "day,{},,{},,,,{},{:.5},{},{}{}",
                day.day,
                tz,
                day.effective_ms,
                day.effective_ms as f64 / 60000.0,
                day.activity_count,
                day.coverage,
                if notes { "," } else { "" }
            )?;
        }
    } else {
        write!(out, "{{\"summary\":")?;
        serde_json::to_writer(&mut out, &summary)?;
        write!(out, ",\"records\":[")?;
    }
    for (i, r) in records.iter().enumerate() {
        let start = local(r.start_ms)?;
        let end = local(r.end_ms)?;
        let course = r.course_title.as_deref().unwrap_or("未分类");
        let minutes = r.effective_ms as f64 / 60000.0;
        if csv {
            write!(
                out,
                "{},{},{},{},{},{},{},{},{:.5},{},",
                r.record_type,
                start,
                end,
                tz,
                cell(course),
                cell(&r.kind),
                cell(&r.source),
                r.effective_ms,
                minutes,
                i32::from(r.record_type == "event")
            )?;
            if notes {
                write!(out, ",{}", cell(r.note.as_deref().unwrap_or_default()))?;
            }
            writeln!(out)?;
        } else {
            if i > 0 {
                write!(out, ",")?;
            }
            let mut row = json!({"type":r.record_type,"start":start,"end":end,"course":course,"source":r.source,"kind":r.kind,"effectiveMs":r.effective_ms,"minutes":minutes});
            if notes && let Some(note) = &r.note {
                row["note"] = Value::String(note.clone());
            }
            serde_json::to_writer(&mut out, &row)?;
        }
    }
    if !csv {
        write!(out, "]}}")?;
    }
    out.as_file().sync_all()?;
    out.persist(path)
        .map_err(|e| AppError::export_failed(e.error.to_string()))?;
    Ok(())
}
