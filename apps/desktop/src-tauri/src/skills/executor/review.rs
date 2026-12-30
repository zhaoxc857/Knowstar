//! Validate the model's foreign keys and source extracts before any checkpoint.
pub(crate) mod compose;
use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

pub(crate) fn invalid() -> AppError {
    AppError::new(
        "review_output_invalid",
        "Unexpected review output or ungrounded evidence",
    )
}
pub(crate) fn check_ids(expected: &[String], actual: &[String]) -> AppResult<()> {
    let lhs: BTreeSet<_> = expected.iter().collect();
    let rhs: BTreeSet<_> = actual.iter().collect();
    if lhs != rhs || lhs.len() != expected.len() || rhs.len() != actual.len() {
        return Err(AppError::new(
            "review_incomplete",
            "Evidence coverage mismatch",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fact {
    pub topic: String,
    pub aliases: Vec<String>,
    pub condition: String,
    pub claim: String,
    pub quote: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Evidence {
    pub facts: Vec<Fact>,
    pub non_content_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Analysis {
    units: Vec<RawUnit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawUnit {
    slice_id: String,
    facts: Vec<Fact>,
    non_content_reason: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ExpectedSlice<'a> {
    pub id: String,
    pub text: &'a str,
    pub unit: usize,
    pub page: &'a str,
}

// Catch verbatim fragments, not inferred similarities between summaries.
// A complete sentence, identifier or full field must match another page, be
// absent from the entire current page, and be longer than a short term.
fn copied_from_other_page(field: &str, page: &str, other: &str) -> bool {
    let significant = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).nth(7).is_some();
    let field = field.trim();
    if significant(field) && other.contains(field) && !page.contains(field) {
        return true;
    }
    other
        .split(['\n', '。', '！', '？', ';', '；', '!', '?'])
        .map(str::trim)
        .chain(other.split_whitespace().filter(|s| {
            s.chars().any(char::is_alphabetic) && s.chars().any(|c| c.is_ascii_digit())
        }))
        .any(|s| significant(s) && field.contains(s) && !page.contains(s))
}

pub(crate) fn check_analysis(
    value: serde_json::Value,
    expected: &[ExpectedSlice<'_>],
) -> AppResult<Vec<Evidence>> {
    let analysis: Analysis = serde_json::from_value(value).map_err(|_| invalid())?;
    check_ids(
        &expected.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        &analysis
            .units
            .iter()
            .map(|u| u.slice_id.clone())
            .collect::<Vec<_>>(),
    )?;
    let mut units = analysis
        .units
        .into_iter()
        .map(|u| (u.slice_id, (u.facts, u.non_content_reason)))
        .collect::<HashMap<_, _>>();
    // Cache verification may pass a long page's entire slice list.
    let multiple_pages = expected.windows(2).any(|w| w[0].unit != w[1].unit);
    expected
        .iter()
        .map(|slice| {
            let (facts, reason) = units.remove(&slice.id).ok_or_else(invalid)?;
            let copied = |value: &String| {
                multiple_pages
                    && expected.iter().any(|other| {
                        slice.unit != other.unit
                            && copied_from_other_page(value, slice.page, other.text)
                    })
            };
            if facts.is_empty() != reason.is_some()
                || reason
                    .as_ref()
                    .is_some_and(|s| s.trim().is_empty() || copied(s))
            {
                return Err(invalid());
            }
            for f in &facts {
                if f.topic.trim().is_empty()
                    || f.claim.trim().is_empty()
                    || f.aliases.iter().any(|a| a.trim().is_empty())
                    || f.quote.trim().is_empty()
                    || !slice.text.contains(f.quote.as_str())
                    || [&f.topic, &f.condition, &f.claim]
                        .into_iter()
                        .chain(&f.aliases)
                        .any(copied)
                {
                    return Err(invalid());
                }
            }
            Ok(Evidence {
                facts,
                non_content_reason: reason,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn single<'a>(id: &str, unit: usize, text: &'a str) -> ExpectedSlice<'a> {
        ExpectedSlice {
            id: id.to_string(),
            text,
            unit,
            page: text,
        }
    }

    #[test]
    fn b7_isolate_sibling_text_across_summary_fields() {
        use serde_json::json;
        let expected = [
            single("a", 0, "归并排序 原页摘录"),
            single("b", 1, "归并排序 后页独有标记KS_B14"),
        ];
        let fact = json!({"topic":"归并排序","aliases":["Merge sort"],"condition":"","claim":"递归分治","quote":"原页摘录"});
        let sibling = json!({"topic":"归并排序","aliases":[],"condition":"","claim":"后页独有标记KS_B14","quote":"后页独有"});
        let check = |facts: serde_json::Value, reason: serde_json::Value| {
            check_analysis(
                json!({"units":[
                    {"sliceId":"b","facts":[sibling],"nonContentReason":null},
                    {"sliceId":"a","facts":facts,"nonContentReason":reason}
                ]}),
                &expected,
            )
        };
        assert!(check(json!([fact]), json!(null)).is_ok());
        for field in ["claim", "topic", "condition", "aliases", "quote"] {
            let mut crossed = fact.clone();
            let foreign = "例如后页独有标记KS_B14。";
            crossed[field] = if field == "aliases" {
                json!([foreign])
            } else if field == "quote" {
                json!("后页独有")
            } else {
                json!(foreign)
            };
            assert!(check(json!([crossed]), json!(null)).is_err(), "{field}");
        }
        assert!(check(json!([]), json!("后页独有标记KS_B14")).is_err());
        assert!(copied_from_other_page(
            "例如后页独有的完整长句。",
            "归并排序",
            "归并排序\n后页独有的完整长句。"
        ));
    }

    #[test]
    fn b7_isolate_allows_short_shared_and_same_page_text_but_not_wrong_slice_quotes() {
        use serde_json::json;
        let page = "原页摘录\n本页其余片段的长句\n两页共用的完整定义";
        let expected = [
            ExpectedSlice {
                page,
                ..single("a", 0, "原页摘录")
            },
            ExpectedSlice {
                page,
                ..single("b", 0, "本页其余片段的长句")
            },
            single("c", 1, "归并排序\n两页共用的完整定义"),
        ];
        let check = |quote: &str| {
            check_analysis(
                json!({"units":[
                    {"sliceId":"a","facts":[{"topic":"归并排序","aliases":[],"condition":"两页共用的完整定义","claim":"本页其余片段的长句","quote":quote}]},
                    {"sliceId":"b","facts":[{"topic":"归并排序","aliases":[],"condition":"","claim":"本页其余片段的长句","quote":"本页其余"}]},
                    {"sliceId":"c","facts":[{"topic":"归并排序","aliases":[],"condition":"","claim":"两页共用的完整定义","quote":"归并排序"}]}
                ]}),
                &expected,
            )
        };
        assert!(check("原页摘录").is_ok());
        assert!(check("本页其余").is_err());
    }

    #[test]
    fn b4_exact_coverage() {
        let ids = vec!["1".to_string(), "2".to_string()];
        assert!(check_ids(&ids, &ids).is_ok());
        for bad in [vec!["1"], vec!["1", "1"], vec!["1", "2", "3"]] {
            let actual = bad.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                check_ids(&ids, &actual).unwrap_err().code,
                "review_incomplete"
            );
        }
    }

    #[test]
    fn b4_refuse_blank_fields_invented_evidence_and_false_cover() {
        let mut fact = serde_json::json!({"topic":"排序","aliases":[],"condition":"","claim":"归并排序","quote":"Merge sort"});
        let check = |v: &serde_json::Value| {
            check_analysis(
                serde_json::json!({"units":[{"sliceId":"s","facts":[v],"nonContentReason":null}]}),
                &[single("s", 0, "Merge sort")],
            )
        };
        assert!(check(&fact).is_ok());
        for key in ["topic", "claim", "quote"] {
            let mut bad = fact.clone();
            bad[key] = " ".into();
            assert!(check(&bad).is_err());
        }
        fact["quote"] = "out of range".into();
        assert_eq!(check(&fact).unwrap_err().code, "review_output_invalid");
        fact["quote"] = "Merge sort".into();
        fact["chunkId"] = "forged".into();
        assert!(check(&fact).is_err());
        for reason in [serde_json::Value::Null, serde_json::json!(" ")] {
            assert!(check_analysis(serde_json::json!({"units":[{"sliceId":"s","facts":[],"nonContentReason":reason}]}),&[single("s",0,"Merge sort")]).is_err());
        }
    }
}
