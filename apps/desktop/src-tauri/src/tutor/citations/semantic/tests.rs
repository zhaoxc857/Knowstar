use super::*;

fn excerpt_map() -> HashMap<String, String> {
    HashMap::from([
        ("a".into(), "Source A.".into()),
        ("b".into(), "Source B.".into()),
        ("x".into(), "private unrequested material".into()),
    ])
}

#[test]
fn checks_whole_claims_and_only_their_cited_text() {
    let raw = "Previous context. 质量为 2.5 kg。[[cite:a|p.3]] [cite:b]\n公式 $x=[cite:x]$，复核 [[cite:b]]。\n\x60[cite:x]\x60";
    let batch = Review::build(raw, &excerpt_map());
    assert_eq!(batch.claims.len(), 2);
    assert_eq!(batch.claims[0].claim, "质量为 2.5 kg");
    assert_eq!(batch.claims[1].sources.len(), 1);
    assert!(!batch.messages()[1].content.contains("private unrequested"));
    assert!(!batch.messages()[1].content.contains("Previous context"));
    let checks = batch
        .parse(
            r#"{"checks":[{"id":2,"verdict":"contradicted","used":[2]},
        {"id":1,"verdict":"supported","used":[2]}]}"#,
        )
        .unwrap();
    let result = batch.render(raw, &checks, true);
    assert!(!result.contains("[[cite:a"));
    assert!(result.contains("[cite:b]"));
    assert!(result.contains("〔可能与原文冲突，请核对〕[[cite:b]]"));
    assert!(result.contains("\x60[cite:x]\x60"));
    let invalid = r#"{"checks":[{"id":1,"verdict":"supported","used":[2]},{"id":2,"verdict":"supported","used":[1]}]}"#;
    assert_eq!(
        batch.verdicts(invalid),
        Some(vec![Some(Verdict::Supported), None])
    );
    assert!(
        batch
            .parse(&invalid.replace("\"id\":2", "\"id\":1"))
            .is_none()
    );
}

#[test]
fn rejects_cross_claim_sources_without_losing_other_verdicts() {
    let raw = "甲[cite:a]。乙[cite:b]。丙[cite:a][cite:a]";
    let batch = Review::build(raw, &excerpt_map());
    let reply = r#"{"checks":[{"id":1,"verdict":"insufficient","used":[]},
        {"id":2,"verdict":"contradicted","used":[1]},
        {"id":3,"verdict":"supported","used":[1]}]}"#;
    let checks = batch.parse(reply).unwrap();
    assert!(checks[1].is_none());
    assert_eq!(batch.claims[2].sources.len(), 1);
    assert_eq!(
        batch.render(raw, &checks, true),
        "甲〔原文依据不足〕。乙[cite:b]。丙[cite:a]"
    );
}

#[test]
fn refuses_malformed_verdicts_and_untrusted_generated_prose() {
    let text = "A claim [cite:a][cite:b].";
    let review = Review::build(text, &excerpt_map());
    let valid = r#"{"checks":[{"id":1,"verdict":"insufficient","used":[]}]}"#;
    assert_eq!(
        review.render(text, &review.parse(valid).unwrap(), false),
        "A claim (insufficient source evidence)."
    );
    for raw in [
        r#"{"checks":[]}"#,
        "not a verdict",
        r#"{"checks":[{"id":1,"verdict":"supported","used":[]}]}"#,
        r#"{"checks":[{"id":1,"verdict":"contradicted","used":[1,1]}]}"#,
        r#"{"checks":[{"id":1,"verdict":"supported","used":[99]}]}"#,
        r#"{"checks":[{"id":1,"verdict":"supported","used":[1],"output":"insert me"}]}"#,
        r#"{"checks":[{"id":1,"verdict":"insufficient","used":[1]}]}"#,
    ] {
        assert!(review.verdicts(raw).is_none_or(|v| v == [None]), "{raw}");
    }
}

#[test]
fn incomplete_sources_do_not_trigger_a_false_negative() {
    let mut excerpts = excerpt_map();
    excerpts.insert("b".into(), "长".repeat(MAX_EXCERPT + 1));
    let review = Review::build("组合断言 [cite:a][cite:b]", &excerpts);
    assert!(review.incomplete);
    assert!(review.claims.is_empty());
    let long = "claim [cite:a]\n".repeat(MAX_CLAIMS + 1);
    let review = Review::build(&long, &excerpts);
    assert!(review.incomplete);
    assert_eq!(review.claims.len(), MAX_CLAIMS);
    assert!(
        Review::build("Example \x60[cite:a]\x60", &excerpts)
            .claims
            .is_empty()
    );
}

#[test]
fn grouped_sources_with_separators_are_checked_together_and_pruned_cleanly() {
    for joiner in ["、", ", ", "，", "；", "; "] {
        let raw = format!("两条都成立[cite:a]{joiner}[[cite:b]]。后一句[cite:a]。");
        let batch = Review::build(&raw, &excerpt_map());
        assert_eq!(batch.claims.len(), 2);
        assert_eq!(batch.claims[0].sources.len(), 2);
        assert_eq!(batch.claims[1].claim, "后一句");
        let reply = |used: &str| {
            format!(
                r#"{{"checks":[{{"id":1,"verdict":"supported","used":{used}}},{{"id":2,"verdict":"supported","used":[1]}}]}}"#
            )
        };
        let render = |used: &str| batch.render(&raw, &batch.parse(&reply(used)).unwrap(), true);
        assert_eq!(render("[1,2]"), raw);
        assert_eq!(render("[1]"), "两条都成立[cite:a]。后一句[cite:a]。");
        assert_eq!(render("[2]"), "两条都成立[[cite:b]]。后一句[cite:a]。");
        let reply = reply("[]").replacen("supported", "insufficient", 1);
        assert_eq!(
            batch.render(&raw, &batch.parse(&reply).unwrap(), true),
            "两条都成立〔原文依据不足〕。后一句[cite:a]。"
        );
    }
}

#[test]
fn incomplete_group_cannot_appear_supported_by_its_first_fragment() {
    let review = Review::build("甲与乙[cite:a]、[cite:absent]", &excerpt_map());
    assert!(review.incomplete);
    assert!(review.claims.is_empty());
}

#[test]
fn punctuation_inside_math_and_code_does_not_drop_the_subject() {
    for claim in [
        "当 $n! > 1$ 时成立",
        "若 $P(x;y)$ 成立",
        "Given `a!; b` the condition holds",
    ] {
        let raw = format!("Other material. {claim} [cite:a]");
        let review = Review::build(&raw, &excerpt_map());
        assert_eq!(review.claims[0].claim, claim);
    }
}

#[test]
fn only_local_loopback_is_automatic() {
    let url = "http://127.0.0.1:11434/v1";
    assert!(policy(None, ProviderKind::Local, url));
    assert!(!policy(Some("off"), ProviderKind::Local, url));
    assert!(!policy(
        None,
        ProviderKind::Local,
        "https://host.example/v1"
    ));
    assert!(!policy(None, ProviderKind::OpenaiCompatible, url));
    assert!(!policy(None, ProviderKind::Chatgpt, url));
    assert!(policy(Some("on"), ProviderKind::Chatgpt, url));
}
