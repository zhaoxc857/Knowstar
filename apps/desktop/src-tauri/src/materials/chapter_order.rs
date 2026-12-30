//! Course order comes from chapter markers, never from arbitrary numbers in a topic.
//! Equal or unknown positions keep the caller's deterministic import order.
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"第\s*([零〇一二两三四五六七八九十百千0-9]+)\s*(?:章|讲|节|课|篇|单元|部分|册)",
        r"|(?:^|[^a-z0-9])(?:chapter|chap|ch|lecture|lec|lesson|unit|module|week|section|part|no|n|l|p)[ ._:#-]*([0-9]+(?:\.[0-9]+)*)",
    )).unwrap()
});
static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[【\[(]?\s*([0-9]{1,3}(?:[.-][0-9]{1,3})*)(?:$|[^0-9a-z])|([一二两三四五六七八九十百千零〇]+)[、.])").unwrap()
});
static FRONT_MATTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:前言|序言|绪论|引言|导论|preface|introduction|prologue)(?:$|[\s:_.-])")
        .unwrap()
});
static VOLUME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\(\s*([上中下])\s*\)|([上中下])(?:册|篇|卷))").unwrap());

fn number(s: &str) -> Option<u32> {
    let (mut total, mut digits) = (0u32, 0u32);
    for c in s.chars() {
        let unit = match c {
            '十' => 10,
            '百' => 100,
            '千' => 1000,
            _ => {
                let digit = match c {
                    '〇' => 0,
                    '两' => 2,
                    _ => c.to_digit(10).or_else(|| {
                        "零一二三四五六七八九"
                            .chars()
                            .position(|n| n == c)
                            .map(|i| i as u32)
                    })?,
                };
                digits = digits.checked_mul(10)?.checked_add(digit)?;
                continue;
            }
        };
        total = total.checked_add(digits.max(1).checked_mul(unit)?)?;
        digits = 0;
    }
    total.checked_add(digits)
}

fn chapter_key(title: &str) -> Option<Vec<u32>> {
    parse_key(title, false)
}

/// A generated topic can omit the chapter number carried by the filename.
/// Ignore page labels in citations when comparing it with the source.
pub(crate) fn needs_chapter_title(source: &str, heading: &str) -> bool {
    let Some(source_key) = chapter_key(source).filter(|key| !key.is_empty()) else {
        return false;
    };
    let heading = heading.split("[cite:").next().unwrap_or_default();
    let heading = heading.trim_start_matches([' ', '*', '_', '`']);
    // A more specific heading is fine, but it must retain every part in
    // the source (for example chapter 3, part 10, or volume two).
    parse_key(heading, true).is_none_or(|key| !key.starts_with(&source_key))
}

fn parse_key(title: &str, heading: bool) -> Option<Vec<u32>> {
    // Fold full-width ASCII including digits, brackets and dots.
    let normalized: String = title
        .trim()
        .chars()
        .map(|c| match c {
            '！'..='～' => ((c as u32 - 0xfee0) as u8 as char).to_ascii_lowercase(),
            _ => c.to_ascii_lowercase(),
        })
        .collect();
    let mut key = Vec::new();
    let prefix = PREFIX.captures(&normalized).map(|c| c.extract::<1>().1[0]);
    for captures in MARKER.captures_iter(&normalized) {
        // A reference like “回顾第十章” in a heading is not its position.
        if heading && key.is_empty() && captures.get(0)?.start() != 0 {
            break;
        }
        // For "02_topic_P1" the prefix is the chapter, P1 its part.
        if key.is_empty()
            && let Some(prefix) = prefix
        {
            let marker = captures
                .get(0)?
                .as_str()
                .trim_start_matches(|c: char| !c.is_alphanumeric());
            if marker.starts_with('p') || marker.starts_with("section") {
                for n in prefix.split(['.', '-']) {
                    key.push(number(n)?);
                }
            }
        }
        let (_, [value]) = captures.extract();
        for n in value.split('.') {
            key.push(number(n)?);
        }
    }
    if key.is_empty() {
        if !heading && FRONT_MATTER.is_match(&normalized) {
            return Some(key);
        }
        for n in prefix?.split(['.', '-']) {
            key.push(number(n)?);
        }
    }
    if let Some(volume) = VOLUME.captures(&normalized) {
        let (_, [part]) = volume.extract();
        key.push(match part {
            "上" => 1,
            "中" => 2,
            _ => 3,
        });
    }
    Some(key)
}

pub(crate) fn sort_by_chapter<T>(items: &mut [T], title: impl Fn(&T) -> &str) {
    items.sort_by_cached_key(|item| {
        let key = chapter_key(title(item));
        (key.is_none(), key)
    });
}

/// A permutation into the physical outline, only when siblings need reordering.
/// Keep unnumbered headings in place and move each numbered subtree as a unit.
pub(crate) fn generation_order(sections: &[super::SectionNode]) -> Option<Vec<usize>> {
    if sections.len() < 2 {
        return None;
    }
    let mut siblings: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    let mut keys = Vec::with_capacity(sections.len());
    for (i, section) in sections.iter().enumerate() {
        siblings
            .entry(section.parent_id.as_deref())
            .or_default()
            .push(i);
        keys.push(parse_key(&section.title, true));
    }
    let mut changed = false;
    for group in siblings.values_mut() {
        for run in group.chunk_by_mut(|a, b| keys[*a].is_some() && keys[*b].is_some()) {
            if !run.is_sorted_by_key(|&i| &keys[i]) {
                run.sort_by_key(|&i| &keys[i]);
                changed = true;
            }
        }
    }
    if !changed {
        return None;
    }

    let mut pending = siblings.remove(&None)?;
    pending.reverse();
    let mut result = Vec::with_capacity(sections.len());
    while let Some(i) = pending.pop() {
        result.push(i);
        if let Some(children) = siblings.remove(&Some(sections[i].id.as_str())) {
            pending.extend(children.into_iter().rev());
        }
    }
    // Incomplete or cyclic outlines must not lose any sections.
    (result.len() == sections.len()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_titles_keep_distinct_parts_of_the_same_chapter() {
        assert!(needs_chapter_title(
            "N3_逻辑_P10",
            "第三章 逻辑 [[cite:source|p.10]]"
        ));
        assert!(needs_chapter_title("第十二章（下）", "第十二章（上）"));
        assert!(!needs_chapter_title("N3_逻辑_P10", "第三章 第十节 逻辑"));
        assert!(!needs_chapter_title("第二章", "**第二章 第三节**"));
    }

    #[test]
    fn chapter_order_understands_course_notation_without_treating_dates_as_chapters() {
        for (s, expected) in [
            ("第 十一 章", vec![11]),
            ("第一百零二章 第三节", vec![102, 3]),
            ("第〇讲", vec![0]),
            ("第二十单元", vec![20]),
            ("二、基础", vec![2]),
            ("Ｃｈ．０２．１０ Limits", vec![2, 10]),
            ("Lecture01-Sorting.pptx", vec![1]),
            ("N3_逻辑门电路_P10 (1)", vec![3, 10]),
            ("第五章(1) (1)", vec![5]),
            ("1.2.10 - topic", vec![1, 2, 10]),
            ("概率论 第四章（下）", vec![4, 3]),
            ("2026 年课件 Chapter 12 Part 2", vec![12, 2]),
        ] {
            assert_eq!(chapter_key(s), Some(expected), "{s}");
        }
        for s in [
            "2026-12-28 复习",
            "CS101",
            "期末试卷 (2)",
            "3D 模型",
            "第二次作业",
            "notes",
        ] {
            assert_eq!(chapter_key(s), None, "{s}");
        }
    }

    #[test]
    fn chapter_order_keeps_introductions_first_and_nested_parts_in_their_chapters() {
        let mut names = [
            "10_专题_P1",
            "附录",
            "02_专题_P2",
            "前言",
            "02_专题_P1",
            "Chapter 1",
        ];
        sort_by_chapter(&mut names, |s| s);
        assert_eq!(
            names,
            [
                "前言",
                "Chapter 1",
                "02_专题_P1",
                "02_专题_P2",
                "10_专题_P1",
                "附录"
            ]
        );
        assert_eq!(parse_key("回顾第十章", true), None);
    }

    #[test]
    fn chapter_order_compares_number_paths_and_keeps_ties_stable() {
        let mut names = [
            "拓展",
            "1.10",
            "第十讲",
            "1.2",
            "第2章",
            "2.0",
            "Chapter 02",
            "附录",
        ];
        sort_by_chapter(&mut names, |s| s);
        assert_eq!(
            names,
            [
                "1.2",
                "1.10",
                "第2章",
                "Chapter 02",
                "2.0",
                "第十讲",
                "拓展",
                "附录"
            ]
        );
    }
}
