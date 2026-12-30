//! Model-visible facts contain no storage identifiers. Only the server joins
//! fact ids back to verified pages, and constructs Markdown source containers.
use super::{Evidence, check_ids, invalid};
use crate::{error::AppResult, review_contract::ReviewStyle};
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) fn style_rule(style: &str) -> AppResult<&'static str> {
    match style {
        "layered" => Ok(
            "Lead with essentials, then explain why and when they apply. Separate extensions and include a self-check.",
        ),
        "primer" => Ok(
            "Start with prerequisites and intuition. Explain a worked example step by step and check understanding.",
        ),
        "cram" => Ok(
            "Give a compact reference of conclusions, formulas and their conditions, common pitfalls and a pre-exam checklist.",
        ),
        "exam" => Ok(
            "Explain how to recognize the question type. Show solution steps, scoring criteria, variants and frequent errors.",
        ),
        _ => Err(crate::error::AppError::new(
            "review_scope_invalid",
            "Unknown review style",
        )),
    }
}

pub(crate) fn source_block(keys: &[String]) -> AppResult<String> {
    if keys.is_empty() || keys.iter().any(|key| key.trim().is_empty()) {
        return Err(invalid());
    }
    let refs = serde_json::json!({"keys": keys});
    Ok(format!(":::review-source\n{refs}\n:::"))
}

fn contains_path(body: &str) -> bool {
    // Check the raw input, including TeX arguments and code spans. Decimal
    // points and sentence punctuation do not form a filename extension.
    if body
        .split(|c: char| c.is_whitespace() || "$([{<\"'«【（“‘，。：,;:".contains(c))
        .any(|s| {
            let word = s
                .trim_start_matches(['*', '_', '\u{0060}'])
                .trim_end_matches(['.', ')', '}', ']', '*', '_', '\u{0060}']);
            // HDL slides illustrate comments with // or /*...*/. Match
            // only the delimiters and optional dots, never a path segment.
            let block_marker = word
                .strip_prefix("/*")
                .and_then(|s| s.strip_suffix("*/"))
                .is_some_and(|s| s.chars().all(|c| matches!(c, '.' | '…')));
            (word.starts_with('/') && word.len() > 1 && word != "//" && !block_marker)
                || word.starts_with("./")
                || word.starts_with(".\\")
                || word.split(['/', '\\']).skip(1).any(|name| {
                    name.rsplit_once('.').is_some_and(|(stem, extension)| {
                        !stem.is_empty() && extension.starts_with(char::is_alphabetic)
                    })
                })
        })
    {
        return true;
    }

    // A double backslash starts a network path in prose, but is also the
    // row separator in a matrix. Permit it only inside parsed math, never
    // a leading UNC prefix or an embedded server/share pair.
    if !body.contains(r"\\") {
        return false;
    }
    let mut offset = 0;
    for (ev, span) in Parser::new_ext(body, Options::ENABLE_MATH).into_offset_iter() {
        if let Event::InlineMath(tex) | Event::DisplayMath(tex) = ev {
            // A cases or aligned row may begin with a single variable
            // immediately followed by a binary operator, e.g. \\R\cdot S=0.
            // Require a known environment and an exact, delimited operator.
            let (first, _) = tex.split_once(r"\\").unwrap_or_default();
            let multiline = ["cases", "aligned", "array", "matrix"].iter().any(|name| {
                first.contains(&format!(r"\begin{{{name}}}"))
                    && tex.contains(&format!(r"\end{{{name}}}"))
            });
            let row_operator = |host: &str, share: &str| {
                multiline
                    && host.len() == 1
                    && host.as_bytes()[0].is_ascii_alphabetic()
                    && share.split_once(char::is_whitespace).is_some_and(|(op, rhs)| {
                        matches!(op, "cdot" | "times" | "oplus" | "le" | "ge" | "leq" | "geq" | "neq")
                            && rhs.trim_start().starts_with(char::is_alphanumeric)
                    })
            };
            if body[offset..span.start].contains(r"\\")
                || tex.trim_start().starts_with(r"\\")
                || tex.split(r"\\").skip(1).any(|s| {
                    s.split_once('\\').is_some_and(|(host, share)| {
                        !host.is_empty()
                            && host
                                .chars()
                                .all(|c| c.is_alphanumeric() || ".-_".contains(c))
                            && !share.starts_with("end{")
                            && !row_operator(host, share)
                    })
                })
            {
                return true;
            }
            offset = span.end;
        }
    }
    body[offset..].contains(r"\\")
}

// CommonMark without math interprets [x+y](x-y) as a link. Require a
// parsed math span around the entire product, plus a narrow expression in
// the parentheses. Never accept links in surrounding prose or file targets.
fn bracket_product(
    body: &str,
    span: std::ops::Range<usize>,
    spans: &[std::ops::Range<usize>],
) -> bool {
    let Some((_, factor)) = body[span.clone()]
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(')'))
        .and_then(|s| s.split_once("]("))
    else {
        return false;
    };
    factor.contains(['+', '-', '*', '^', '='])
        && factor
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || r"+-*^=_(){}\".contains(c))
        && factor.split(['+', '-', '*', '^', '=']).all(|term| {
            term.len() == 1
                || term.contains(['{', '}', '(', ')'])
                || term
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        })
        && spans
            .get(spans.partition_point(|m| m.end <= span.start))
            .is_some_and(|m| m.start < span.start && span.end < m.end)
}

pub(crate) fn safe(body: &str, inline: bool) -> AppResult<()> {
    let lower = body.to_ascii_lowercase();
    let spans = std::cell::LazyCell::new(|| {
        Parser::new_ext(body, Options::ENABLE_MATH)
            .into_offset_iter()
            .filter_map(|(ev, span)| {
                matches!(ev, Event::InlineMath(_) | Event::DisplayMath(_)).then_some(span)
            })
            .collect::<Vec<_>>()
    });
    if body.trim().is_empty()
        || inline && body.contains(['\n', '\r'])
        || [
            "[[",
            ":::",
            "![",
            "://",
            "file:",
            "data:",
            "javascript:",
            ":\\",
            r"\href",
            r"\url",
            r"\includegraphics",
            "../",
            "..\\",
            "~/",
            "~~~",
            "```",
        ]
        .iter()
        .any(|s| lower.contains(s))
        || contains_path(body)
        || Parser::new(body)
            .into_offset_iter()
            .any(|(ev, span)| match ev {
                Event::Html(_)
                | Event::InlineHtml(_)
                | Event::Start(Tag::Image { .. } | Tag::Heading { .. }) => true,
                Event::Start(Tag::Link { .. }) => !bracket_product(body, span, &spans),
                _ => false,
            })
    {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    pub fact_id: String,
    pub topic: String,
    aliases: Vec<String>,
    pub condition: String,
    pub claim: String,
    #[serde(skip)]
    pub page: usize,
    #[serde(skip)]
    local_part: Option<usize>,
    #[serde(skip)]
    pub also_on: Vec<usize>,
}

fn norm(name: &str) -> String {
    name.split_whitespace().collect::<String>().to_lowercase()
}

pub(crate) fn summaries(pages: &[Vec<Evidence>], local_pages: &[usize]) -> AppResult<Vec<Summary>> {
    let mut facts = Vec::new();
    for (page, evidence) in pages.iter().enumerate() {
        let mut seen = HashSet::new();
        let local = local_pages.binary_search(&page).is_ok();
        for (part, f) in evidence.iter().flat_map(|e| &e.facts).enumerate() {
            if !local && !seen.insert((&f.topic, &f.aliases, &f.condition, &f.claim)) {
                continue;
            }
            if !f.condition.is_empty() {
                safe(&f.condition, true)?;
            }
            facts.push(Summary {
                fact_id: format!("f{}", facts.len() + 1),
                topic: f.topic.clone(),
                aliases: f.aliases.clone(),
                condition: f.condition.clone(),
                claim: f.claim.clone(),
                page,
                local_part: local.then_some(part),
                also_on: Vec::new(),
            });
        }
    }
    if facts.is_empty() {
        return Err(invalid());
    }
    // Keep contiguous raw excerpts in reading order, including repeated
    // pieces of a long page. Summarized claims can still be clustered.
    if !local_pages.is_empty() {
        return Ok(facts);
    }
    // Keep related candidates close across overview request boundaries.
    facts.sort_by_cached_key(|f| {
        (
            norm(&f.claim),
            std::iter::once(&f.topic)
                .chain(&f.aliases)
                .map(|a| norm(a))
                .min(),
            norm(&f.condition),
        )
    });
    Ok(facts)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Topic {
    topic: String,
    groups: Vec<Assignment>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Assignment {
    condition: String,
    fact_ids: Vec<String>,
}

fn items<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> AppResult<Vec<T>> {
    let list = if value.is_array() {
        value
    } else {
        if value.as_object().is_none_or(|obj| obj.len() != 1) {
            return Err(invalid());
        }
        value.get(key).ok_or_else(invalid)?
    };
    serde_json::from_value(list.clone()).map_err(|_| invalid())
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Group {
    pub topic: String,
    pub style: ReviewStyle,
    pub condition: String,
    pub facts: Vec<Summary>,
    #[serde(skip)]
    pub topic_index: usize,
}

#[derive(Default)]
pub(crate) struct Outline {
    // An alias match alone cannot prove identity, especially across batches.
    candidates: HashMap<(String, String), usize>,
    aliases: HashMap<(String, String), usize>,
    names: Vec<String>,
    groups: BTreeMap<(usize, String), Group>,
}

impl Outline {
    pub(crate) fn accept(&mut self, expected: &[Summary], value: &Value) -> AppResult<()> {
        let topics = items::<Topic>(value, "topics")?;
        let ids = topics
            .iter()
            .flat_map(|t| &t.groups)
            .flat_map(|g| g.fact_ids.iter().cloned())
            .collect::<Vec<_>>();
        check_ids(
            &expected
                .iter()
                .map(|f| f.fact_id.clone())
                .collect::<Vec<_>>(),
            &ids,
        )?;
        let by_id = expected
            .iter()
            .map(|f| (&f.fact_id, f))
            .collect::<HashMap<_, _>>();
        for t in topics {
            safe(&t.topic, true)?;
            if t.groups.is_empty() {
                return Err(invalid());
            }
            // Within a validated topic, a rule and a worked example need
            // not have identical claims. Names must still intersect.
            let mut related = HashMap::new();
            for g in t.groups {
                if g.fact_ids.is_empty() {
                    return Err(invalid());
                }
                if !g.condition.is_empty() {
                    safe(&g.condition, true)?;
                }
                for id in g.fact_ids {
                    let f = by_id[&id];
                    let keys = std::iter::once(&f.topic)
                        .chain(&f.aliases)
                        .map(|a| (norm(a), norm(&f.claim)))
                        .collect::<Vec<_>>();
                    let aliases = f
                        .aliases
                        .iter()
                        .map(|a| (norm(&t.topic), norm(a)))
                        .filter(|(title, alias)| title != alias)
                        .collect::<Vec<_>>();
                    let index = keys
                        .iter()
                        .find_map(|key| self.candidates.get(key).copied())
                        .or_else(|| keys.iter().find_map(|(term, _)| related.get(term).copied()))
                        .or_else(|| {
                            aliases
                                .iter()
                                .find_map(|key| self.aliases.get(key).copied())
                        })
                        .unwrap_or_else(|| {
                            self.names.push(t.topic.trim().to_owned());
                            self.names.len() - 1
                        });
                    for key in keys {
                        related.entry(key.0.clone()).or_insert(index);
                        self.candidates.entry(key).or_insert(index);
                    }
                    for alias in aliases {
                        self.aliases.entry(alias).or_insert(index);
                    }
                    // A model cannot discard a stated condition or invent one.
                    let condition = f.condition.trim();
                    self.groups
                        .entry((index, norm(condition)))
                        .or_insert_with(|| Group {
                            topic: self.names[index].clone(),
                            topic_index: index,
                            condition: condition.to_owned(),
                            style: ReviewStyle::Layered,
                            facts: Vec::new(),
                        })
                        .facts
                        .push(f.clone());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Vec<Group> {
        self.groups.into_values().collect()
    }

    // Styles belong to selected pages, never to model-authored topic assignments.
    // Collapse duplicate claims only within a single condition and style, retaining
    // every source locally even when the writer receives just one fact.
    pub(crate) fn styled(self, styles: &[ReviewStyle]) -> AppResult<Vec<Group>> {
        let mut groups = Vec::<Group>::new();
        let mut first = HashMap::new();
        for mut group in self.finish() {
            let mut style_indices = HashMap::new();
            let mut claims = HashMap::<(ReviewStyle, String), usize>::new();
            group.facts.sort_by_key(|f| (f.page, f.local_part));
            for f in std::mem::take(&mut group.facts) {
                let style = *styles.get(f.page).ok_or_else(invalid)?;
                let page = first.entry((group.topic_index, style)).or_insert(f.page);
                *page = (*page).min(f.page);
                let index = *style_indices.entry(style).or_insert_with(|| {
                    groups.push(Group {
                        style,
                        ..group.clone()
                    });
                    groups.len() - 1
                });
                let facts = &mut groups[index].facts;
                if f.local_part.is_some() {
                    facts.push(f);
                    continue;
                }
                let key = (style, f.claim.trim().to_owned());
                if let Some(&i) = claims.get(&key) {
                    facts[i].also_on.push(f.page);
                } else {
                    claims.insert(key, facts.len());
                    facts.push(f);
                }
            }
        }
        groups.sort_by_key(|g| {
            (
                g.topic_index,
                first[&(g.topic_index, g.style)],
                g.facts[0].page,
            )
        });
        Ok(groups)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Origin {
    Source,
    Supplement,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Block {
    pub origin: Origin,
    pub body: String,
    pub fact_ids: Vec<String>,
}
pub(crate) fn blocks(groups: &[Group], value: &Value) -> AppResult<Vec<Block>> {
    let blocks = items::<Block>(value, "blocks")?;
    let parents = groups
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.facts.iter().map(move |f| (&f.fact_id, i)))
        .collect::<HashMap<_, _>>();
    let mut seen = HashSet::new();
    let mut last = None;
    let mut output = Vec::new();
    for mut b in blocks {
        safe(&b.body, false)?;
        if b.origin == Origin::Supplement && b.fact_ids.is_empty() {
            b.fact_ids = last
                .as_ref()
                .map(|(_, ids): &(usize, Vec<String>)| ids.clone())
                .ok_or_else(invalid)?;
        }
        let group = *parents
            .get(b.fact_ids.first().ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let mut ids = HashSet::new();
        if b.fact_ids
            .iter()
            .any(|id| parents.get(id) != Some(&group) || !ids.insert(id))
        {
            return Err(invalid());
        }
        if b.origin == Origin::Source {
            seen.extend(b.fact_ids.iter().cloned());
            last = Some((group, b.fact_ids.clone()));
        } else if last.as_ref().is_none_or(|(i, _)| *i != group) {
            return Err(invalid());
        }
        output.push(b);
    }
    if seen.len() != parents.len() {
        return Err(invalid());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b6_four_styles() {
        let rules = ["layered", "primer", "cram", "exam"].map(|s| style_rule(s).unwrap());
        assert_eq!(std::collections::BTreeSet::from(rules).len(), 4);
        assert!(style_rule("brief").is_err());
    }

    fn assignment(ids: &[&str]) -> Value {
        serde_json::json!({"topics":[{"topic":"归并排序","groups":[{"condition":"","factIds":ids}]}]})
    }
    #[test]
    fn b5_model_grouped_rule_and_distinct_worked_example_share_header() {
        let rule = Summary {
            local_part: None,
            also_on: Vec::new(),
            fact_id: "f1".into(),
            page: 0,
            topic: "卡诺图".into(),
            aliases: vec!["K-map".into()],
            claim: "首尾相邻".into(),
            condition: "规则".into(),
        };
        let mut example = rule.clone();
        example.fact_id = "f2".into();
        example.page = 1;
        example.claim = "跨边界圈组例题".into();
        example.condition = "例题".into();
        let mut outline = Outline::default();
        outline
            .accept(
                &[rule, example],
                &serde_json::json!({"topics":[{"topic":"卡诺图","groups":[
            {"condition":"规则","factIds":["f1"]},{"condition":"例题","factIds":["f2"]}]}]}),
            )
            .unwrap();
        let groups = outline.finish();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].topic_index, groups[1].topic_index);
        assert_ne!(groups[0].condition, groups[1].condition);
    }

    #[test]
    fn b5_aliases_do_not_override_definitions_or_conflicting_conditions() {
        let mut f = Summary {
            local_part: None,
            also_on: Vec::new(),
            fact_id: "f1".into(),
            page: 0,
            topic: "归并排序".into(),
            aliases: vec!["Merge sort".into()],
            claim: "分治".into(),
            condition: "数组".into(),
        };
        let mut outline = Outline::default();
        outline.accept(&[f.clone()], &assignment(&["f1"])).unwrap();
        f.topic = "Merge sort".into();
        f.aliases.clear();
        f.fact_id = "f2".into();
        f.page = 1;
        outline.accept(&[f.clone()], &assignment(&["f2"])).unwrap();
        f.condition = "链表".into();
        f.fact_id = "f3".into();
        f.page = 2;
        outline.accept(&[f.clone()], &assignment(&["f3"])).unwrap();
        f.claim = "另一概念".into();
        f.fact_id = "f4".into();
        f.page = 3;
        assert!(
            outline
                .accept(&[f.clone()], &assignment(&["f4", "f4"]))
                .is_err()
        );
        assert!(outline.accept(&[f.clone()], &assignment(&["f1"])).is_err());
        outline.accept(&[f], &assignment(&["f4"])).unwrap();
        let groups = outline.finish();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].topic_index, groups[1].topic_index);
        assert_ne!(groups[0].topic_index, groups[2].topic_index);
        assert_eq!(groups[0].facts.len() + groups[1].facts.len(), 3);
        assert!(blocks(&groups,&serde_json::json!([{"body":"混淆","origin":"source","factIds":["f1","f2","f3","f4"]}])).is_err());
    }

    #[test]
    fn b5_unsafe_markdown() {
        for bad in [
            "[[cite:forged|p.4]]",
            ":::review-source",
            "<p>bad</p>",
            "![ad](https://t)",
            "C:\\private",
            "/home/private",
            "[x](a/b)",
        ] {
            assert!(safe(bad, false).is_err(), "{bad}");
        }
        assert!(safe("有序序列 $a < b$，复杂度为 $O(n \\log n)$。", false).is_ok());
    }

    #[test]
    fn b5_markup_allows_math_with_decimals_punctuation_and_matrix_rows() {
        for body in [
            r"比值为 $\frac{1.5}{2}$。",
            r"The angle is $\alpha$.",
            r"取 $\left.\frac{1.5}{x}\right|_{x=2}$ 和 $f(x)/y$。",
            r"$$\begin{matrix}1.5 & 2 \\ 3 & 4\end{matrix}$$",
            r"比例 $x/2.5$，$x/\alpha$，系数 $\alpha=0.25$。",
        ] {
            assert!(safe(body, false).is_ok(), "{body}");
            assert!(safe(body, true).is_ok(), "{body}");
        }
    }

    #[test]
    fn row_with_variable_and_operator_is_not_a_network_share() {
        let cases = r"$$\begin{cases}Q^{n+1}=S+\overline{R}Q^{n}\\R\cdot S=0\end{cases}$$";
        assert!(safe(cases, false).is_ok());
        assert!(safe(r"$\begin{aligned}A=B\\x\geq y\end{aligned}$", true).is_ok());
        for bad in [
            r"\\R\cdot S=0",
            r"$a\\R\cdot S=0$",
            r"$$\begin{cases}a\\R\share\end{cases}$$",
            r"$$\begin{cases}a\\server\cdot S=0\end{cases}$$",
            r"$$\begin{cases}a\\R\cdot\secret\end{cases}$$",
            r"$$\begin{cases}a\\R\cdotfiles S=0\end{cases}$$",
            r"$$\begin{cases}a\\R\cdot S=0\file.png\end{cases}$$",
        ] {
            assert!(safe(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn retains_isolated_hdl_comment_markers_without_admitting_network_paths() {
        for body in [
            "`module voter3(A, B, C, F); // 三人表决电路`",
            "`assign Y = A & B; // both asserted`",
            "使用 `/*.....*/` 形式的块注释，也可以使用 `//...` 形式的单行注释。",
            "`/*…*/` 或 `/**/`",
        ] {
            assert!(safe(body, false).is_ok());
        }
        for body in [
            "`//server/share/file.pdf`",
            "`wire y; // /private/file`",
            "`wire y; // https://example.org`",
            "`// assets/figure.png`",
            "`/*private*/`",
            "`/*...*/secret`",
            "`/*...*/ /secret`",
            "`/*/private/file.pdf*/`",
        ] {
            assert!(safe(body, false).is_err());
        }
    }

    #[test]
    fn b5_markup_rejects_paths_and_links_even_with_math_delimiters() {
        for body in [
            r"来源：C:/private",
            r"来源：/private/example",
            r"图示 assets/figure.png",
            r"See assets\figure.png.",
            r"查看 ./assets",
            r"图示 assets\figure.png",
            r"访问 \\host\share",
            r"$\\host\share$",
            r"$\text{C:\secret.txt}$",
            r"$\text{assets/figure.png}$",
            r"$\includegraphics{private}$",
            r"$\href{local}{链接}$",
            r"$\url{local}$",
            r"见 [外链](./secret)",
            r"见 file:///secret",
        ] {
            assert!(safe(body, false).is_err(), "{body}");
        }
    }

    #[test]
    fn recognizes_bracketed_boolean_products_only_inside_math_not_links() {
        let product = r"[(B+C)(\overline{B}D+A)+A\overline{B}C](A+C+\overline{D})";
        assert!(safe(&format!("$$F={product}$$"), false).is_ok());
        assert!(safe(r"取 $[x+y](x-y)$。", true).is_ok());
        for body in [
            product,
            "[x+y](x-y)",
            "$[x+y](x-y)$ [x](hidden)",
            "$[label](notes.pdf)$",
            "$[x](a/b)$",
            "$[x](chapter)$",
            "$[x](my-link)$",
            "$[x](#ref)$",
            "$[x](https://example.org)$",
        ] {
            assert!(safe(body, false).is_err(), "{body}");
        }
    }

    #[test]
    fn b5_source_block() {
        let keys = vec!["r1".to_owned(), "r2".to_owned()];
        assert_eq!(
            source_block(&keys).unwrap(),
            ":::review-source\n{\"keys\":[\"r1\",\"r2\"]}\n:::"
        );
        assert!(source_block(&[]).is_err());
    }
}
