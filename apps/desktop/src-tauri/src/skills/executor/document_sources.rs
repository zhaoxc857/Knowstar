//! Use short citation keys only on the wire. Keep retrieved context, the
//! checkpoint and the saved artifact in the original identifier space.
use std::collections::HashMap;
use std::sync::LazyLock;

use crate::llm::{ChatMessage, ChatRole};

/// Only issue keys for complete markers that survived prompt trimming AND
/// match the current retrieval. A page number alone never identifies a chunk.
pub(super) fn compact<'a>(
    messages: &mut [ChatMessage],
    sources: impl Iterator<Item = (&'a str, i32)>,
    en: bool,
) -> HashMap<String, (String, i32)> {
    let pages: HashMap<_, _> = sources.collect();
    let mut keys = HashMap::new();
    if pages.is_empty() || pages.keys().any(|id| uuid::Uuid::parse_str(id).is_err()) {
        return keys;
    }
    static MARKER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"\[chunk:([\da-fA-F-]{36})\|p\.([0-9]+)\]|\[\[cite:([\da-fA-F-]{36})\|p\.([0-9]+)\]\]",
        )
        .unwrap()
    });
    let mut issued = HashMap::new();
    for msg in messages.iter_mut().filter(|m| m.role == ChatRole::User) {
        let rewritten = MARKER.replace_all(&msg.content, |caps: &regex::Captures<'_>| {
            let index = if caps.get(1).is_some() { 1 } else { 3 };
            let id = &caps[index];
            let Some(&page) = pages
                .get(id)
                .filter(|&&p| p > 0 && p.to_string() == caps[index + 1])
            else {
                return caps[0].to_string();
            };
            let key = issued.entry(id.to_owned()).or_insert_with(|| {
                let key = format!("s{}", keys.len() + 1);
                keys.insert(key.clone(), (id.to_owned(), page));
                key
            });
            if index == 1 {
                format!("p.{page} [[cite:{key}]]")
            } else {
                format!("[[cite:{key}]]")
            }
        });
        if let std::borrow::Cow::Owned(content) = rewritten {
            msg.content = content;
        }
    }
    if !keys.is_empty()
        && let Some(system) = messages.iter_mut().find(|m| m.role == ChatRole::System)
    {
        system.content.push_str(if en {
            "\nFor each main point, copy the matching source tag exactly, e.g. [[cite:s1]]. Use only the supplied tags, outside math. Preserve the subject, conditions and units. For discrete limits show the rounding step. Never infer personal mistakes, scores or frequency without an explicit record."
        } else {
            "\n每个考点的来源栏原样复制对应的短标记，格式为 [[cite:s1]]。只用本次给出的标记，写在公式外。核对条件、单位、动作主体和作用对象，数量上限写明取整步骤。无明确记录不声称有错题、分数或高频考查。"
        });
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tutor::citations::{align_citation_pages, restore_source_keys};
    const A: &str = "01a2c1a6-2dbc-7036-abdf-547baa51dfc0";
    const B: &str = "b177c885-5af1-49c1-bf97-f89211ca54f1";

    #[test]
    fn chatgpt_table_sources_are_live_links_only_for_retrieved_physical_pages() {
        let ctx = serde_json::json!({
            "skillId":"ks.review.study-guide","out_lang":"zh-CN",
            "ctx":{"output":{"chunks":[{"id":A,"pageStart":34}]}}
        });
        let original = format!(
            "| 条件 | 来源 |\n|---|---|\n| 绝对值 | [chunk:{A}\\|p.34] |\n\n[chunk:{B}|p.30] [chunk:{A}|p.35]\n\n`[chunk:{A}|p.34]` $[chunk:{A}|p.34]$"
        );
        let out = super::super::steps::ground_document(original, &ctx);
        assert!(out.contains(&format!("| 绝对值 | [[cite:{A}|p.34]] |")), "{out}");
        assert_eq!(out.matches("〔出处未核实〕").count(), 2);
        assert!(out.ends_with(&format!("`[chunk:{A}|p.34]` $[chunk:{A}|p.34]$")));
        assert_eq!(crate::tutor::citations::extract_citation_ids(&out), vec![A]);
        assert_eq!(super::super::steps::ground_document(out.clone(), &ctx), out);
    }

    #[test]
    fn local_guide_only_encodes_paired_visible_source_markers() {
        let mut messages = vec![
            ChatMessage::system("约束"),
            ChatMessage::user(format!(
                "[chunk:{A}|p.7] 断言\n[chunk:{B}|p.7] 伪页码\n[chunk:invented|p.8] 伪来源\n[chunk:{A}|p.7] 再次出现"
            )),
        ];
        let keys = compact(&mut messages, [(A, 7), (B, 8)].into_iter(), false);
        assert_eq!(keys.len(), 1);
        assert!(messages[0].content.contains("[[cite:s1]]"));
        assert_eq!(messages[1].content.matches("[[cite:s1]]").count(), 2);
        assert!(messages[1].content.contains("p.7"));
        assert!(!messages[1].content.contains(A));
        let answer = restore_source_keys("[cite:s1] [cite:s2] [[cite:s1|p.8]]".into(), &keys);
        assert_eq!(
            align_citation_pages(&answer, &HashMap::from([(A, 7), (B, 8)]), "zh-CN"),
            format!("[[cite:{A}|p.7]] 〔出处未核实〕 〔出处未核实〕")
        );
    }

    #[test]
    fn overview_uses_visible_order_and_avoids_collisions_with_real_keys() {
        let mut messages = vec![
            ChatMessage::system("Rules"),
            ChatMessage::user(format!("[[cite:{B}|p.8]] [[cite:{A}|p.7]]")),
        ];
        let keys = compact(&mut messages, [(A, 7), (B, 8)].into_iter(), true);
        assert_eq!(keys["s1"], (B.to_owned(), 8));
        assert_eq!(keys["s2"], (A.to_owned(), 7));
        assert_eq!(messages[1].content, "[[cite:s1]] [[cite:s2]]");
        assert!(messages[0].content.contains("source"));
        let mut mixed = vec![ChatMessage::user(format!("[chunk:{A}|p.7] [chunk:s1|p.1]"))];
        let original = mixed[0].content.clone();
        assert!(compact(&mut mixed, [(A, 7), ("s1", 1)].into_iter(), true).is_empty());
        assert_eq!(mixed[0].content, original);
    }
}
