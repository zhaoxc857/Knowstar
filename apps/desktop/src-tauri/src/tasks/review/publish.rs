//! The last task checkpoint and every artifact row share the caller's transaction.
use super::{
    cards,
    manifest::{self, readable},
    quote::{self, Plan, SKILL},
};
use crate::{
    db::now_millis,
    error::AppResult,
    review_contract::{
        ReviewCoverage, ReviewCoverageState, ReviewDetail, ReviewKind, ReviewLanguage, ReviewMeta,
        ReviewRef, ReviewRefState, ReviewStyle,
    },
    skills::executor::{
        ScopeContext, persist_document_artifact_in_tx, resolve_scope_context,
        review::{
            compose::{Block, Group, Origin, source_block},
            invalid,
        },
    },
    tasks::repo,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn scope(tx: &Connection, plan: &Plan) -> AppResult<ScopeContext> {
    let m = &plan.manifest;
    let mut selected =
        resolve_scope_context(tx, manifest::scope_kind(&m.draft), &m.draft.scope_id, None)?;
    selected.course_id = Some(m.course_id.clone());
    selected.sections.retain(|s| {
        !s.is_virtual
            && plan.pages.iter().any(|p| {
                p.material_id == s.material_id
                    && readable(p)
                    && p.reader_page
                        .is_some_and(|n| (s.page_start..=s.page_end).contains(&n))
            })
    });
    Ok(selected)
}

struct Sources {
    meta: ReviewMeta,
    pages: Vec<Value>,
    keys: Vec<Vec<String>>,
    citations: Vec<Vec<String>>,
}
fn sources(tx: &Connection, plan: &Plan, scope: &ScopeContext) -> AppResult<Sources> {
    let mut meta = ReviewMeta {
        version: 1,
        digest: quote::fingerprint(&plan.manifest)?,
        kind: ReviewKind::General,
        base_artifact_id: None,
        parts: plan.manifest.draft.parts.clone(),
        refs: Vec::new(),
        coverage: Vec::new(),
    };
    let mut pages = Vec::new();
    let mut keys = Vec::new();
    let mut citations = Vec::new();
    let mut chunk = tx.prepare(
        "SELECT page_start,page_end FROM chunk WHERE id=?1 AND material_id=?2
        AND ?3 BETWEEN page_start AND page_end",
    )?;
    let selected = plan
        .pages
        .iter()
        .filter(|p| readable(p))
        .filter_map(|p| p.reader_page.map(|n| (&p.material_id, n)))
        .collect::<HashSet<_>>();
    for p in &plan.pages {
        let title = scope
            .materials
            .iter()
            .find(|(id, ..)| id == &p.material_id)
            .and_then(|(_, _, name, ..)| name.rsplit(['/', '\\']).next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("—");
        let (state, coverage) = match p.state.as_str() {
            "ready" => (ReviewRefState::Ready, ReviewCoverageState::Complete),
            "partial" => (ReviewRefState::Partial, ReviewCoverageState::Partial),
            "unreadable" => (ReviewRefState::Unreadable, ReviewCoverageState::Unreadable),
            _ => return Err(manifest::incomplete()),
        };
        meta.coverage.push(ReviewCoverage {
            material_id: p.material_id.clone(),
            page: p.page,
            state: coverage,
        });
        let mut page_keys = Vec::new();
        let mut cites = Vec::new();

        let mut add = |chunk_id: Option<String>, image_id: Option<String>| {
            let key = format!("r{}", meta.refs.len() + 1);
            page_keys.push(key.clone());
            meta.refs.push(ReviewRef {
                key,
                material_id: p.material_id.clone(),
                material_title: title.to_owned(),
                revision: p.revision.clone(),
                page: p.page,
                chunk_id,
                image_id,
                state,
            });
        };
        if readable(p) {
            use rusqlite::OptionalExtension;
            for id in &p.chunk_ids {
                if id.is_empty()
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                {
                    continue;
                }
                let span = chunk
                    .query_row(params![id, p.material_id, p.reader_page], |r| {
                        Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?))
                    })
                    .optional()?;
                if let Some((start, end)) = span
                    && (start..=end).all(|n| selected.contains(&(&p.material_id, n)))
                {
                    add(Some(id.clone()), None);
                    cites.push(format!("[[cite:{id}|p.{}]]", p.page));
                }
            }
            for id in &p.image_ids {
                let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM rs_page_image WHERE material_id=?1 AND revision=?2 AND page=?3 AND image_id=?4)",
                    params![p.material_id,p.revision,p.page,id],|r|r.get(0))?;
                if !valid {
                    return Err(manifest::stale());
                }
                add(None, Some(id.clone()));
            }
            if cites.is_empty() && p.image_ids.is_empty() {
                add(None, None);
            }
        }
        pages.push(json!({"materialId":p.material_id,"materialTitle":title,"revision":p.revision,
            "page":p.page,"readerPage":p.reader_page,"pageDigest":p.page_digest,"state":p.state,"keys":page_keys}));
        keys.push(page_keys);
        citations.push(cites);
    }
    meta.validate()?;
    Ok(Sources {
        meta,
        pages,
        keys,
        citations,
    })
}

fn style_title(style: ReviewStyle, en: bool) -> &'static str {
    match (style, en) {
        (ReviewStyle::Layered, false) => "分层式复习",
        (ReviewStyle::Layered, true) => "Layered review",
        (ReviewStyle::Primer, false) => "零基础速成",
        (ReviewStyle::Primer, true) => "Primer",
        (ReviewStyle::Cram, false) => "考前宝典",
        (ReviewStyle::Cram, true) => "Exam checklist",
        (ReviewStyle::Exam, false) => "题型应试",
        (ReviewStyle::Exam, true) => "Exam practice",
    }
}

type TopicAnchors = (String, Vec<(String, i32)>);
pub(super) struct Base {
    pub id: String,
    pub digest: String,
    pub topics: Vec<TopicAnchors>,
}

fn language_and_detail(plan: &Plan) -> (&'static str, &'static str) {
    let draft = &plan.manifest.draft;
    (
        if draft.out_lang == ReviewLanguage::EnUs {
            "en-US"
        } else {
            "zh-CN"
        },
        match draft.detail {
            ReviewDetail::Brief => "brief",
            ReviewDetail::Standard => "standard",
            ReviewDetail::Deep => "deep",
        },
    )
}

pub(super) fn load_base(db: &Connection, plan: &Plan, id: &str) -> AppResult<Base> {
    use super::personal::denied;
    let (lang, detail) = language_and_detail(plan);
    let (digest, snapshot, metadata, body) = db
        .query_row(
            "SELECT v.digest,v.source_json,a.metadata_json,a.content_md
         FROM rs_review_version v JOIN artifact a ON v.artifact_id=a.id
         WHERE v.artifact_id=?1 AND v.kind='general' AND v.base_artifact_id IS NULL
         AND a.deleted_at IS NULL AND a.course_id=?2 AND a.skill_id=?3
         AND a.stage='review' AND a.output_type='document' AND a.out_lang=?4 AND a.detail_tier=?5",
            params![id, plan.manifest.course_id, SKILL, lang, detail],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(denied)?;
    let mut current = sources(db, plan, &scope(db, plan)?)?;
    current.meta.digest = digest;
    let meta: Value = serde_json::from_str(&metadata).map_err(|_| denied())?;
    let raw: Value = serde_json::from_str(&snapshot).map_err(|_| denied())?;
    if raw["version"] != 1
        || current.meta.digest.is_empty()
        || meta["reviewV1"] != serde_json::to_value(&current.meta)?
        || raw["parts"] != json!(current.meta.parts)
        || raw["pages"] != json!(current.pages)
        || raw["refs"] != json!(current.meta.refs)
        || raw["coverage"] != json!(current.meta.coverage)
    {
        return Err(denied());
    }
    let mut topics = vec![];
    for topic in raw["topics"].as_array().ok_or_else(denied)? {
        let name = topic["topic"].as_str().ok_or_else(denied)?;
        crate::skills::executor::review::compose::safe(name, true).map_err(|_| denied())?;
        let keys = topic["keys"]
            .as_array()
            .filter(|k| !k.is_empty())
            .ok_or_else(denied)?;
        let mut anchors = std::collections::BTreeSet::new();
        for key in keys {
            let reference = current
                .meta
                .refs
                .iter()
                .find(|r| key == &r.key)
                .ok_or_else(denied)?;
            anchors.insert((reference.material_id.clone(), reference.page));
        }
        topics.push((name.to_string(), anchors.into_iter().collect()));
    }
    if topics.is_empty() {
        return Err(denied());
    }
    Ok(Base {
        id: id.to_owned(),
        digest: quote::fingerprint(&(id, snapshot, metadata, body))?,
        topics,
    })
}

pub(super) fn save_personal(
    tx: &Transaction<'_>,
    id: &str,
    plan: &Plan,
    md: &str,
) -> AppResult<String> {
    let base = plan.base.as_ref().ok_or_else(super::personal::denied)?;
    let scope = scope(tx, plan)?;
    let mut src = sources(tx, plan, &scope)?;
    src.meta.kind = ReviewKind::Personal;
    src.meta.base_artifact_id = Some(base.id.clone());
    src.meta.validate()?;
    let (lang, detail) = language_and_detail(plan);
    let title = if lang == "en-US" {
        "Personal supplement"
    } else {
        "个人复习补充"
    };
    let aid = persist_document_artifact_in_tx(
        tx,
        id,
        SKILL,
        "review",
        "document",
        title,
        md,
        lang,
        Some(detail),
        &scope,
        None,
        Some(&serde_json::to_value(&src.meta)?),
    )?;
    let snapshot = json!({"version":1,"parts":src.meta.parts,"pages":src.pages,"refs":src.meta.refs,"coverage":src.meta.coverage,"topics":[]});
    tx.execute("INSERT INTO rs_review_version(artifact_id,task_id,kind,base_artifact_id,digest,source_json,created_at)
        VALUES(?1,?2,'personal',?3,?4,?5,?6)",params![aid,id,base.id,src.meta.digest,snapshot.to_string(),now_millis()])?;
    Ok(aid)
}

// Deduplicate only consecutive, identical source explanations in one
// topic/style/condition group. Retain every original page anchor and leave
// supplements, omissions and the approval journal untouched.
fn fold_repeats<'a>(content: Vec<&'a Block>, omitted: &str) -> Vec<(&'a Block, Vec<&'a String>)> {
    let mut merged: Vec<(&Block, Vec<&String>)> = Vec::new();
    for block in content {
        if block.origin == Origin::Source
            && block.body.trim() != omitted
            && let Some((prev, ids)) = merged.last_mut()
            && prev.origin == Origin::Source
            && prev.body.trim() == block.body.trim()
        {
            ids.extend(&block.fact_ids);
        } else {
            merged.push((block, block.fact_ids.iter().collect()));
        }
    }
    merged
}

fn render(
    groups: &[Group],
    blocks: &[Block],
    questions: &cards::Bound,
    s: &Sources,
    en: bool,
) -> AppResult<(String, Vec<Value>)> {
    let by_id = groups
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.facts.iter().map(move |f| (&f.fact_id, (i, f))))
        .collect::<HashMap<_, _>>();
    let mut grouped = vec![Vec::new(); groups.len()];
    for block in blocks {
        let (index, _) = by_id
            .get(block.fact_ids.first().ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        grouped[*index].push(block);
    }
    let mut paragraphs = Vec::new();
    let missing = blocks.iter().filter(|b| b.body == super::local::omitted(en)).count();
    if missing > 0 {
        if missing == blocks.len() { return Err(manifest::incomplete()); }
        paragraphs.push(if en {
            format!("**{missing} explanations require source review.** Follow their page links to check the material.")
        } else {
            format!("**有 {missing} 处讲解暂缺**，请按文中提示打开对应原页。")
        });
    }
    let mut mapping = Vec::new();
    let mixed = groups
        .windows(2)
        .filter(|w| w[0].topic_index == w[1].topic_index && w[0].style != w[1].style)
        .map(|w| w[0].topic_index)
        .collect::<HashSet<_>>();
    let mut previous = None;
    let mut previous_style = None;
    // Ordered writers send one group per page. Fold across that boundary
    // only when no exercise separates two identical explanations.
    let mut sections = groups.iter().zip(grouped).peekable();
    while let Some((mut group, mut content)) = sections.next() {
        if content.is_empty() {
            return Err(manifest::incomplete());
        }
        while let Some((next, following)) = sections.peek() {
            if group.topic_index != next.topic_index || group.style != next.style
                || group.condition != next.condition || group.topic != next.topic
                || questions.has_questions(group)
                || !content.last().zip(following.first()).is_some_and(|(a, b)| {
                    a.origin == Origin::Source && b.origin == Origin::Source
                        && a.body.trim() != super::local::omitted(en)
                        && a.body.trim() == b.body.trim()
                })
            {
                break;
            }
            let (next, following) = sections.next().ok_or_else(invalid)?;
            content.extend(following);
            group = next;
        }
        if previous != Some(group.topic_index) {
            paragraphs.push(format!("## {}", group.topic));
            previous = Some(group.topic_index);
            previous_style = None;
        }
        if mixed.contains(&group.topic_index) && previous_style != Some(group.style) {
            paragraphs.push(format!("### {}", style_title(group.style, en)));
            previous_style = Some(group.style);
        }
        if !group.condition.is_empty() {
            paragraphs.push(format!(
                "**{}** {}",
                if en { "Condition" } else { "适用条件" },
                group.condition
            ));
        }
        for (block, fact_ids) in fold_repeats(content, super::local::omitted(en)) {
            if block.origin == Origin::Supplement {
                paragraphs.push(
                    if en {
                        "**AI supplement**"
                    } else {
                        "**AI 补充**"
                    }
                    .into(),
                );
            }
            paragraphs.push(block.body.trim().into());
            if block.origin == Origin::Source {
                let mut keys = Vec::new();
                let mut cites = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                for id in &fact_ids {
                    let (_, fact) = *by_id.get(id).ok_or_else(invalid)?;
                    seen.insert(fact.page);
                    seen.extend(fact.also_on.iter().copied());
                }
                for page in seen {
                    keys.extend_from_slice(&s.keys[page]);
                    cites.extend_from_slice(&s.citations[page]);
                }
                if !cites.is_empty() {
                    paragraphs.push(cites.join(" "));
                }
                paragraphs.push(source_block(&keys)?);
                mapping.push(
                    json!({"topic":group.topic,"condition":group.condition,"style":group.style,
                    "factIds":fact_ids,"keys":keys}),
                );
            }
        }
        questions.render(group, &mut paragraphs);
    }
    if questions.shortage {
        let note = if en {
            "Some questions were omitted because they lacked sources, failed validation or repeated an existing question."
        } else {
            "已跳过部分练习，原因可能是来源不足、题目重复或校验未通过。"
        };
        paragraphs.push(note.to_owned());
    }
    Ok((paragraphs.join("\n\n") + "\n\n", mapping))
}

pub(super) fn save(
    tx: &Transaction<'_>,
    id: &str,
    plan: &Plan,
    groups: &[Group],
    blocks: &[Block],
    deck: &cards::Deck,
) -> AppResult<String> {
    let scope = scope(tx, plan)?;
    let s = sources(tx, plan, &scope)?;
    let draft = &plan.manifest.draft;
    let en = draft.out_lang == ReviewLanguage::EnUs;
    let questions = deck.prepare(tx, plan, id)?;
    let (md, mapping) = render(groups, blocks, &questions, &s, en)?;
    let task = repo::get_task_view(tx, id)?;
    let (lang, detail) = language_and_detail(plan);
    let aid = persist_document_artifact_in_tx(
        tx,
        id,
        SKILL,
        "review",
        "document",
        &task.title,
        &md,
        lang,
        Some(detail),
        &scope,
        Some(&draft.addon_skill_ids),
        Some(&serde_json::to_value(&s.meta)?),
    )?;
    questions.bind(tx, &aid, &plan.manifest.course_id)?;
    let snapshot = json!({"version":1,"parts":s.meta.parts,"pages":s.pages,"refs":s.meta.refs,"coverage":s.meta.coverage,"topics":mapping});
    tx.execute(
        "INSERT INTO rs_review_version(artifact_id,task_id,kind,digest,source_json,created_at)
        VALUES(?1,?2,'general',?3,?4,?5)",
        params![aid, id, s.meta.digest, snapshot.to_string(), now_millis()],
    )?;
    Ok(aid)
}
