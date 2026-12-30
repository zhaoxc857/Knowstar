//! Deterministic chapter and page order for direct, per-source writing.
//! Quote, execution and interrupted-job verification must use the same batches.
use super::{
    manifest::incomplete,
    quote::{self, Limit, Writer, Writing},
};
use crate::{
    error::AppResult,
    review_contract::{ReviewStyle, SourceUnit},
    skills::executor::{
        estimate_messages_tokens,
        review::compose::{self, Group, Summary},
    },
};

fn title(raw: &str) -> &str {
    let s = raw.trim();
    for prefix in ["幻灯片 ", "Slide "] {
        if let Some((number, rest)) = s
            .strip_prefix(prefix)
            .and_then(|x| x.split_once([':', '：']))
            && number.trim().parse::<u32>().is_ok()
            && !rest.trim().is_empty()
        {
            return rest.trim();
        }
    }
    s
}

pub(super) fn groups(
    facts: &[Summary],
    pages: &[SourceUnit],
    styles: &[ReviewStyle],
    english: bool,
) -> AppResult<Vec<Group>> {
    let mut facts = facts.iter().collect::<Vec<_>>();
    facts.sort_by_key(|fact| fact.page);
    let mut groups = Vec::<Group>::new();
    let mut previous_material = None;
    for fact in facts {
        let page = pages.get(fact.page).ok_or_else(incomplete)?;
        let style = *styles.get(fact.page).ok_or_else(incomplete)?;
        let name = title(&fact.topic);
        let topic = if compose::safe(name, true).is_ok() {
            name.to_owned()
        } else if english {
            format!("Page {}", page.page)
        } else {
            format!("第 {} 页", page.page)
        };
        let topic_index = groups
            .last()
            .filter(|g| g.topic == topic && previous_material == Some(&page.material_id))
            .map_or(groups.len(), |g| g.topic_index);
        previous_material = Some(&page.material_id);
        groups.push(Group {
            topic_index,
            topic,
            condition: fact.condition.clone(),
            style,
            facts: vec![fact.clone()],
        });
    }
    Ok(groups)
}

pub(super) fn prompt_tokens(groups: &[Group], w: &Writing) -> AppResult<usize> {
    let wire = serde_json::to_value(groups)?;
    Ok(estimate_messages_tokens(&quote::compose_messages(w, &wire)))
}

fn section_number(group: &Group) -> Option<&str> {
    let line = group
        .facts
        .first()?
        .claim
        .lines()
        .find(|s| !s.trim().is_empty())?;
    let name = line
        .trim_start_matches(['#', ' '])
        .split_whitespace()
        .next()?;
    let mut parts = name.split('.');
    (name.contains('.')
        && parts.clone().count() <= 5
        && parts.all(|n| !n.is_empty() && n.len() < 4 && n.bytes().all(|b| b.is_ascii_digit())))
    .then_some(name)
}

pub(super) fn batches<'a>(
    mut items: &'a [Group],
    pages: &[SourceUnit],
    w: &Writing,
    limit: &Limit,
) -> AppResult<Vec<&'a [Group]>> {
    let subscription = w.writer == Writer::Subscription;
    let cap = match (subscription, w.detail.as_str()) {
        (true, "brief") => 14,
        (true, "deep") => 7,
        (true, _) => 10,
        (false, "brief") => 5,
        (false, "deep") => 3,
        (false, _) => 4,
    };

    let mut chunks = Vec::new();
    while let Some(first) = items.first() {
        let first_page = first.facts[0].page;
        let mut section = section_number(first);
        let mut n = 0;
        for group in items.iter().take(cap) {
            let next = section_number(group);
            if pages[group.facts[0].page].material_id != pages[first_page].material_id
                || group.style != first.style
                || (!subscription && section.zip(next).is_some_and(|(a, b)| a != b))
                || (!subscription && prompt_tokens(&items[..=n], w)? > limit.prompt)
            {
                break;
            }
            section = section.or(next);
            n += 1;
        }
        if n == 0 || chunks.len() >= limit.calls {
            return Err(incomplete());
        }
        // On multi-page lessons, finish at a nearby topic boundary when
        // possible. Keep short lessons together in one request.
        if subscription
            && n >= 5
            && n < items.len()
            && items[n - 1].topic_index == items[n].topic_index
            && let Some(end) = ((n * 2 / 3)..n)
                .rev()
                .find(|&i| items[i - 1].topic_index != items[i].topic_index)
        {
            n = end;
        }
        if subscription {
            while n > 0 && prompt_tokens(&items[..n], w)? > limit.prompt {
                n -= 1;
            }
            if n == 0 {
                return Err(incomplete());
            }
        }
        chunks.push(&items[..n]);
        items = &items[n..];
    }
    Ok(chunks)
}

pub(super) fn batch_progress(
    total: usize,
    saved: usize,
    english: bool,
    verify: bool,
) -> Option<(String, f64)> {
    let complete = saved / if verify { 2 } else { 1 };
    if total <= 1 || complete == 0 || complete > total {
        return None;
    }
    let title = if english {
        format!("Write study guide · {complete}/{total} batches")
    } else {
        format!("撰写讲义 · 已完成 {complete}/{total} 批")
    };
    Some((title, complete as f64 / total as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compose_fraction_counts_only_validated_batches_and_waits_for_verification() {
        assert_eq!(batch_progress(0, 0, false, false), None);
        assert_eq!(batch_progress(1, 1, false, false), None);
        assert!(batch_progress(7, 1, false, false).is_some());
        let (title, fraction) = batch_progress(7, 3, false, false).unwrap();
        assert!(title.contains("3/7"));
        assert!((fraction - 3. / 7.).abs() < 0.00001);
        let (title, fraction) = batch_progress(10, 5, true, true).unwrap();
        assert!(title.contains("2/10"));
        assert_eq!(fraction, 0.2);
        assert_eq!(batch_progress(7, 14, false, true).unwrap().1, 1.);
    }
}
