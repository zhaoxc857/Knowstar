//! Only the resolver may read page bodies. Scope membership and physical bounds
//! are checked first, including on confirmation and recovery.
use crate::{
    error::{AppError, AppResult},
    review_contract::{
        ReviewDraft, ReviewPart, ReviewScopeKind, ReviewStyle, SourceRange, SourceUnit,
    },
    skills::executor::{resolve_scope_context, trim_str_to_max_tokens},
};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;

pub(super) type Resolver = fn(&Connection, &[SourceRange]) -> AppResult<Vec<SourceUnit>>;

#[derive(Debug)]
pub(super) struct Selection {
    pub course_id: String,
    pub parts: Vec<ReviewPart>,
    pub units: Vec<SourceUnit>,
    pub styles: Vec<ReviewStyle>,
    pub warnings: Vec<String>,
}

pub(super) fn scope_kind(draft: &ReviewDraft) -> &'static str {
    match draft.scope_kind {
        ReviewScopeKind::Material => "material",
        ReviewScopeKind::Course => "course",
        ReviewScopeKind::Plan => "plan",
    }
}

pub(super) fn invalid() -> AppError {
    AppError::new(
        "review_scope_invalid",
        "Select readable pages from one course",
    )
}

pub(super) fn stale() -> AppError {
    AppError::new(
        "review_source_stale",
        "Source changed, refresh the page selection",
    )
}

pub(super) fn incomplete() -> AppError {
    AppError::new("review_incomplete", "Incomplete page coverage")
}

pub(super) fn readable(unit: &SourceUnit) -> bool {
    matches!(unit.state.as_str(), "ready" | "partial") && !unit.text.trim().is_empty()
}

pub(super) fn select_with(
    conn: &Connection,
    draft: &ReviewDraft,
    resolve: impl FnOnce(&Connection, &[SourceRange]) -> AppResult<Vec<SourceUnit>>,
) -> AppResult<Selection> {
    draft.validate()?;
    let scope = resolve_scope_context(conn, scope_kind(draft), &draft.scope_id, None)
        .map_err(|_| invalid())?;
    let courses: HashMap<_, _> = scope.materials.iter().map(|(id, c, ..)| (id, c)).collect();
    let mut course = scope.course_id.as_ref();
    let mut parts: Vec<ReviewPart> = Vec::new();
    let mut seen = HashMap::new();
    let mut source = conn.prepare(
        "SELECT revision,page_count FROM rs_source WHERE material_id=?1 AND is_current=1",
    )?;
    for part in &draft.parts {
        let r = &part.range;
        let owner = *courses.get(&r.material_id).ok_or_else(invalid)?;
        if course.is_some_and(|id| id != owner) {
            return Err(invalid());
        }
        course = Some(owner);
        let (revision, pages): (String, i32) = source
            .query_row([&r.material_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .ok_or_else(stale)?;
        if revision != r.revision {
            return Err(stale());
        }
        if r.end_page > pages {
            return Err(invalid());
        }
        for page in r.start_page..=r.end_page {
            if let Some(style) = seen.insert((&r.material_id, page), part.style) {
                if style != part.style {
                    return Err(invalid());
                }
                continue;
            }
            if let Some(last) = parts.last_mut()
                && last.style == part.style
                && last.range.material_id == r.material_id
                && last.range.end_page == page - 1
            {
                last.range.end_page = page;
            } else {
                parts.push(ReviewPart {
                    style: part.style,
                    range: SourceRange {
                        start_page: page,
                        end_page: page,
                        ..r.clone()
                    },
                });
            }
        }
    }
    let ranges = parts.iter().map(|p| p.range.clone()).collect::<Vec<_>>();
    let mut units = resolve(conn, &ranges)?;
    if units.len() != seen.len() {
        return Err(incomplete());
    }
    let mut warnings = Vec::new();
    let expected = ranges
        .iter()
        .flat_map(|r| (r.start_page..=r.end_page).map(move |p| (r, p)));
    for (u, (r, page)) in units.iter_mut().zip(expected) {
        if r.material_id != u.material_id || page != u.page {
            return Err(invalid());
        }
        if r.revision != u.revision {
            return Err(stale());
        }
        if u.page_digest.trim().is_empty() {
            return Err(incomplete());
        }
        match u.state.as_str() {
            "hidden" => continue,
            "ready" if readable(u) => (),
            "partial" | "unreadable" => {
                warnings.push(match draft.out_lang {
                    crate::review_contract::ReviewLanguage::EnUs => {
                        format!("{} p.{}: {}", u.material_id, u.page, u.state)
                    }
                    _ => format!(
                        "{} 第 {} 页{}",
                        u.material_id,
                        u.page,
                        if readable(u) {
                            "仅部分可读"
                        } else {
                            "无可读正文"
                        }
                    ),
                });
                if !readable(u) {
                    u.text.clear();
                }
            }
            _ => return Err(incomplete()),
        }
    }
    units.retain(|u| u.state != "hidden");
    if !units.iter().any(readable) {
        return Err(invalid());
    }
    Ok(Selection {
        course_id: course.ok_or_else(invalid)?.clone(),
        parts,
        styles: units
            .iter()
            .map(|u| seen[&(&u.material_id, u.page)])
            .collect(),
        units,
        warnings,
    })
}

fn same(a: &SourceUnit, b: &SourceUnit) -> bool {
    a.material_id == b.material_id
        && a.revision == b.revision
        && a.page == b.page
        && a.reader_page == b.reader_page
        && a.page_digest == b.page_digest
        && a.state == b.state
        && a.text == b.text
        && a.chunk_ids == b.chunk_ids
        && a.image_ids == b.image_ids
}

/// Directory titles can themselves summarize unselected pages. Only use
/// chapters wholly contained in the readable physical pages of this run.
pub(super) fn source_topics(
    db: &Connection,
    pages: &[SourceUnit],
    local: &[usize],
) -> AppResult<Vec<String>> {
    use crate::skills::executor::review::compose::safe;
    let mut by_source = HashMap::new();
    for (index, p) in pages.iter().enumerate().filter(|(_, p)| readable(p)) {
        by_source
            .entry((&p.material_id, &p.revision))
            .or_insert_with(HashMap::new)
            .insert(p.page, index);
    }
    let mut chapters = db.prepare_cached(
        "SELECT start_page,end_page,title FROM rs_chapter
         WHERE material_id=?1 AND revision=?2
         ORDER BY CASE origin WHEN 'manual' THEN 0 WHEN 'ai' THEN 1 ELSE 2 END,
                  end_page-start_page,ord,id",
    )?;
    let mut titles = vec![None; pages.len()];
    for ((id, revision), selected) in by_source {
        let mut rows = chapters.query([id, revision])?;
        while let Some(row) = rows.next()? {
            let start: i32 = row.get(0)?;
            let end: i32 = row.get(1)?;
            if (end - start + 1) as usize > selected.len()
                || !(start..=end).all(|p| selected.contains_key(&p))
            {
                continue;
            }
            let title: String = row.get(2)?;
            if safe(&title, true).is_err() {
                continue;
            }
            let title = title.trim().chars().take(48).collect::<String>();
            for p in start..=end {
                titles[selected[&p]].get_or_insert_with(|| title.clone());
            }
        }
    }
    Ok(local
        .iter()
        .map(|&i| {
            titles[i].take().unwrap_or_else(|| {
                pages[i]
                    .text
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .filter(|line| safe(line, true).is_ok())
                    .map(|line| line.chars().take(48).collect())
                    .unwrap_or_else(|| format!("Page {}", pages[i].page))
            })
        })
        .collect())
}

// Only compare inside the transaction that authorizes the next send or
// commits results. The approved ranges include all materials in the run.
pub(super) fn check_sources(
    tx: &rusqlite::Transaction<'_>,
    plan: &super::quote::Plan,
    resolve: Resolver,
) -> AppResult<()> {
    let m = &plan.manifest;
    let current = select_with(tx, &m.draft, resolve).map_err(|_| stale())?;
    if current.course_id != m.course_id
        || current.parts != m.draft.parts
        || current.units.len() != plan.pages.len()
        || current
            .units
            .iter()
            .zip(&plan.pages)
            .any(|(a, b)| !same(a, b))
        || !plan.topics_match(tx)?
    {
        return Err(stale());
    }
    Ok(())
}

pub(super) fn split(mut text: &str, budget: usize) -> AppResult<Vec<String>> {
    if budget == 0 {
        return Err(incomplete());
    }
    let mut parts = Vec::new();
    while !text.is_empty() {
        // Bound the search even on a multi-megabyte page, and keep every byte
        // after a paragraph boundary (including the newline) for the next slice.
        let end = text.floor_char_boundary(text.len().min(budget.saturating_mul(16)));
        let mut head = trim_str_to_max_tokens(&text[..end], budget);
        if head.is_empty() {
            return Err(incomplete());
        }
        if head.len() < text.len()
            && head.matches('$').count() % 2 == 1
            && let Some(pos) = head.rfind('$')
            && pos > head.len() / 2
        {
            head = &head[..pos];
        }
        parts.push(head.to_owned());
        text = &text[head.len()..];
    }
    Ok(parts)
}

#[cfg(test)]
pub(in crate::tasks) fn fixture(conn: &Connection) -> ReviewDraft {
    let mut req: ReviewDraft = serde_json::from_str(include_str!(
        "../../../../src/lib/review-fixtures/draft.json"
    ))
    .unwrap();
    req.scope_id = crate::materials::course_create(conn, "数电", None)
        .unwrap()
        .id;
    for (id, revision) in [("alpha", "a1"), ("beta", "b1")] {
        conn.execute("INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,warnings_json,created_at,updated_at)
            VALUES(?1,?2,'pdf',?1,?1,?1,3,'ready','[]',1,1)",[id,&req.scope_id]).unwrap();
        conn.execute(
            "INSERT INTO rs_source VALUES(?1,?2,NULL,?1,'test',50,1,1)",
            [id, revision],
        )
        .unwrap();
    }
    req.parts[0].range.start_page = 2;
    req.parts[0].range.end_page = 48;
    req.parts[1].range.start_page = 3;
    req.parts[1].range.end_page = 3;
    let mut repeat = req.parts[0].clone();
    repeat.range.start_page = 12;
    repeat.range.end_page = 12;
    req.parts.push(repeat);
    req
}

#[cfg(test)]
pub(in crate::tasks) fn sample(ranges: &[SourceRange]) -> Vec<SourceUnit> {
    ranges
        .iter()
        .flat_map(|range| {
            (range.start_page..=range.end_page).map(move |page| SourceUnit {
                material_id: range.material_id.clone(),
                revision: range.revision.clone(),
                page,
                reader_page: (page != 9).then_some(page),
                page_digest: format!("d{page}"),
                state: match page {
                    9 => "hidden",
                    11 => "unreadable",
                    12 => "partial",
                    _ => "ready",
                }
                .into(),
                text: match page {
                    1 | 49 | 9 | 11 => "FORBIDDEN".to_owned(),
                    _ => format!("卡诺图 {}-{} 归并排序", range.material_id, page),
                },
                chunk_ids: vec![],
                image_ids: vec![],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rag::chunker::estimate_tokens;

    #[test]
    fn b1_long_page() {
        let original = format!("首列\n{}\n尾列📈", "公式 $x^2$ | 数值\n".repeat(2200));
        let parts = split(&original, 128).unwrap();
        assert!(parts.len() > 40);
        assert!(
            parts
                .iter()
                .all(|p| !p.is_empty() && estimate_tokens(p) <= 128)
        );
        assert_eq!(parts.concat(), original);
        assert!(split("x", 0).is_err());
    }

    #[test]
    fn b1_plan_membership_single_course_and_current_revision() {
        let db = crate::db::open_memory().unwrap();
        let mut draft = fixture(&db);
        draft.scope_kind = crate::review_contract::ReviewScopeKind::Plan;
        draft.scope_id = "p".into();
        db.execute_batch(
            "INSERT INTO study_plan(id,title,created_at,updated_at) VALUES('p','plan',1,1);
             INSERT INTO plan_material VALUES('p','alpha',0);",
        )
        .unwrap();
        let invalid =
            |d: &ReviewDraft| select_with(&db, d, |_, _| unreachable!()).unwrap_err().code;
        assert_eq!(invalid(&draft), "review_scope_invalid");
        db.execute("INSERT INTO plan_material VALUES('p','beta',1)", [])
            .unwrap();
        assert!(select_with(&db, &draft, |_, r| Ok(sample(r))).is_ok());
        let other = crate::materials::course_create(&db, "外课", None)
            .unwrap()
            .id;
        db.execute("UPDATE material SET course_id=?1 WHERE id='beta'", [other])
            .unwrap();
        assert_eq!(invalid(&draft), "review_scope_invalid");
        draft.parts.remove(1);
        draft.parts[1].range.revision = "older".into();
        assert_eq!(invalid(&draft), "review_source_stale");
    }

    #[test]
    fn b1_excludes_neighbours_and_checks_resolver() {
        let conn = crate::db::open_memory().unwrap();
        let draft = fixture(&conn);
        let picked = select_with(&conn, &draft, |_, ranges| Ok(sample(ranges))).unwrap();
        assert_eq!(picked.units.len(), 47);
        assert_eq!(picked.units.iter().filter(|u| readable(u)).count(), 46);
        assert_eq!(picked.warnings.len(), 2);
        assert!(picked.units.iter().all(|u| !u.text.contains("FORBIDDEN")));
        assert_eq!(picked.parts.len(), 2);
        for failure in ["extra", "missing", "wrong", "stale", "empty"] {
            let err = select_with(&conn, &draft, |_, ranges| {
                let mut units = sample(ranges);
                match failure {
                    "extra" => units.push(units[0].clone()),
                    "missing" => {
                        units.pop();
                    }
                    "wrong" => units[0].page = 1,
                    "stale" => units[0].revision = "different".into(),
                    _ => units[0].text.clear(),
                }
                Ok(units)
            })
            .unwrap_err();
            assert_eq!(
                err.code,
                match failure {
                    "wrong" => "review_scope_invalid",
                    "stale" => "review_source_stale",
                    _ => "review_incomplete",
                }
            );
        }
        for page in [0, 9, 11, 51, i32::MAX] {
            let mut invalid = draft.clone();
            invalid.parts.truncate(1);
            invalid.parts[0].range.start_page = page;
            invalid.parts[0].range.end_page = page;
            assert_eq!(
                select_with(&conn, &invalid, |_, r| Ok(sample(r)))
                    .unwrap_err()
                    .code,
                "review_scope_invalid"
            );
        }
        conn.execute(
            "UPDATE course SET is_implicit=2 WHERE id=?1",
            [&draft.scope_id],
        )
        .unwrap();
        assert!(select_with(&conn, &draft, |_, _| unreachable!()).is_err());
    }
}
