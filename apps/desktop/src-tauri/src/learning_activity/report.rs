//! Device-only reports. No external styles, fonts, scripts or personal metadata.
use super::{exports, goals, growth, stats, types::StudyFilter};
use crate::error::{AppError, AppResult};
use rusqlite::Connection;
use std::{io::Write, path::Path};
#[cfg(test)]
mod tests;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn minutes(ms: i64) -> String {
    if (1..60_000).contains(&ms) {
        "&lt;1".into()
    } else {
        (ms / 60_000).to_string()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn write(
    c: &Connection,
    root: &Path,
    path: &Path,
    q: &StudyFilter,
    format: &str,
    lang: &str,
    png: Option<&str>,
    now: i64,
) -> AppResult<()> {
    let mut out = exports::destination(root, path, format)?;
    match (format, png) {
        ("html", None) => html(&mut out, c, q, lang, now)?,
        ("png", Some(encoded)) => {
            // Only accept validated local PNG pixels from the report renderer.
            let bytes = crate::quick_notes::decode_upload(encoded)?;
            let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .map_err(|_| AppError::invalid_input("Invalid report image"))?;
            image
                .to_rgba8()
                .write_to(out.as_file_mut(), image::ImageFormat::Png)
                .map_err(|_| AppError::export_failed("Image export failed"))?;
        }
        _ => return Err(AppError::invalid_input("Invalid report format")),
    }
    out.as_file().sync_all()?;
    out.persist(path)
        .map_err(|e| AppError::export_failed(e.error.to_string()))?;
    Ok(())
}

fn html(
    out: &mut impl Write,
    c: &Connection,
    q: &StudyFilter,
    lang: &str,
    now: i64,
) -> AppResult<()> {
    let summary = stats::summary(c, q, now)?;
    let growth = growth::growth(c, q, now)?;
    let prefs = goals::get(c)?;
    let zh = lang.starts_with("zh");
    let t = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let title = t("学习回顾", "Study report");
    let course = t("课程", "Course");
    let min = t("分钟", "Minutes");
    let events = t("学习活动", "Activities");
    let other = t("未分类", "Unclassified");
    let date = q.from.as_deref().unwrap_or_default();
    let end = q.to.as_deref().unwrap_or_default();
    let scope = match q.course_id.as_deref() {
        None => t("全部课程", "All courses"),
        Some("") => other,
        Some(id) => summary
            .courses
            .iter()
            .find(|r| r.course_id.as_deref() == Some(id))
            .map(|r| r.title.as_str())
            .unwrap_or(t("所选课程", "Selected course")),
    };
    write!(
        out,
        r#"<!doctype html><html lang="{}"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>KnowStar · {title}</title><style>{}</style></head>
<body><header>KNOWSTAR &nbsp; / &nbsp; {title}</header>
<h1>{}</h1><p>{date} — {end} · {}</p><section>"#,
        t("zh-CN", "en"),
        include_str!("report/style.css"),
        escape(scope),
        escape(&summary.timezone)
    )?;
    for (name, value) in [
        (min, minutes(summary.effective_ms)),
        (t("学习日", "Study days"), summary.learning_days.to_string()),
        (events, summary.activity_count.to_string()),
        (t("独立笔记", "Distinct notes"), summary.notes.to_string()),
    ] {
        write!(out, "<div>{name}<strong>{value}</strong></div>")?;
    }
    let auto = summary.days.iter().map(|d| d.auto_ms).sum();
    let manual = summary.days.iter().map(|d| d.manual_exclusive_ms).sum();
    write!(
        out,
        "</section><p>{} {} · {} {} · {} {} · {} {} · {} {}</p>",
        t("自动记录（分钟）", "Automatic minutes"),
        minutes(auto),
        t("补记新增（分钟）", "Added minutes"),
        minutes(manual),
        t("练习", "Attempts"),
        summary.attempts,
        t("复习", "Reviews"),
        summary.reviews,
        t("完成专注", "Completed focus sessions"),
        summary.focuses
    )?;
    if summary
        .days
        .iter()
        .any(|day| matches!(day.coverage.as_str(), "partial" | "unrecorded"))
    {
        write!(
            out,
            "<p>{}</p>",
            t(
                "部分日期记录不完整。没有记录的时段不代表没有学习。",
                "Coverage is incomplete. Unrecorded periods may include study time."
            )
        )?;
    }
    if prefs.enabled {
        let g = goals::progress(c, q, now)?;
        write!(
            out,
            "<p>{} · {} — {} · {} / {} {} · {} / {} {}</p>",
            t("周目标", "Weekly goals"),
            g.week_start,
            g.week_end,
            minutes(g.effective_ms),
            prefs.weekly_minutes,
            min,
            g.learning_days,
            prefs.weekly_days,
            t("天", "days")
        )?;
    }
    write!(
        out,
        "<h2>{}</h2><table><thead><tr><th>{course}</th><th>{min}</th><th>{events}</th><th>{}</th></tr></thead><tbody>",
        t("课程投入", "Study by course"),
        t("当前掌握度", "Current mastery")
    )?;
    for row in &summary.courses {
        if q.course_id
            .as_deref()
            .is_some_and(|id| row.course_id.as_deref().unwrap_or_default() != id)
            || (row.effective_ms == 0 && row.activity_count == 0 && row.mastery.is_none())
        {
            continue;
        }
        let name = if row.course_id.is_none() {
            other.to_owned()
        } else {
            escape(&row.title)
        };
        let score = row
            .mastery
            .map(|x| format!("{:.0}%", 100. * x))
            .unwrap_or_else(|| t("未评估", "Unassessed").into());
        write!(
            out,
            "<tr><th>{name}</th><td>{}</td><td>{}</td><td>{score}</td></tr>",
            minutes(row.effective_ms),
            row.activity_count
        )?;
    }
    write!(
        out,
        "</tbody></table><h2>{}</h2><p>{}</p><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>",
        t("学习证据", "Learning evidence"),
        t(
            "根据保留的答题、错题和复习记录统计。各列为本期 / 前一等长时段，知识点最多列出 100 个。",
            "Based on retained submissions, mistakes and ratings. Each pair compares this period with the previous equal period. Up to 100 topics."
        ),
        t("课程或知识点", "Course or topic"),
        t("证据", "Evidence"),
        t("新增错题", "New mistakes"),
        t("复习评分", "Ratings")
    )?;
    for r in &growth {
        let mut name = if r.course_id.is_none() {
            other.into()
        } else {
            escape(&r.course_title)
        };
        if let Some(topic) = &r.kp_title {
            name.push_str(" · ");
            name.push_str(&escape(topic));
        }
        write!(
            out,
            "<tr><th>{name}</th><td>{} / {}</td><td>{} / {}</td><td>{} / {}</td></tr>",
            r.evidence,
            r.previous_evidence,
            r.mistakes,
            r.previous_mistakes,
            r.reviews,
            r.previous_reviews
        )?;
    }
    write!(out, "</tbody></table></body></html>")?;
    Ok(())
}
