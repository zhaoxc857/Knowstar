use super::*;
use tempfile::tempdir;

#[test]
fn study_context_keeps_questions_and_examples_but_hides_solutions() {
    let text = r#"Principle
:::question
stem: |
  Find $v$.
options:
  - A
  - B
answer: SECRET
explanation: |
  SECRET [[cite:hidden|p.3]]
:::
~~~ks-question
{"question":"Why?","answer":"SECRET","explanation":"SECRET"}
~~~
> :::question
> stem: Again?
> answer: SECRET
> :::
```md
:::question
answer: literal example
:::
```
Conclusion
"#;
    let visible = without_question_solutions(text);
    for expected in ["Principle", "Find $v$.", "A", "B", "Why?", "Again?", "literal example", "Conclusion"] {
        assert!(visible.contains(expected), "{visible}");
    }
    assert!(!visible.contains("SECRET") && !visible.contains("[[cite:hidden"));
    assert_eq!(without_question_solutions(&visible), visible);
    for broken in [
        ":::question\nstem: [\nanswer: SECRET\n:::\n",
        ":::question\nanswer: SECRET",
        "```ks-question\nanswer: SECRET",
    ] {
        assert!(!without_question_solutions(broken).contains("SECRET"));
    }
}

fn sample_citations() -> HashMap<String, ResolvedChunk> {
    let mut map = HashMap::new();
    map.insert(
        "ck_11111111-2222-3333-4444-555555555555".to_string(),
        ResolvedChunk {
            chunk_id: "ck_11111111-2222-3333-4444-555555555555".to_string(),
            material_id: "mat_99999999-8888-7777-6666-555555555555".to_string(),
            material_title: "Linear Algebra".to_string(),
            section_id: "sec_1".to_string(),
            section_title: "Chapter 1 | Vectors".to_string(),
            page_start: 4,
            page_end: 5,
            bbox_json: None,
            snippet: "A vector space is closed\nunder addition.".to_string(),
        },
    );
    map
}

#[test]
fn escaped_table_citations_match_regular_references() {
    let cites = sample_citations();
    let id = cites.keys().next().unwrap();
    let table = format!("| Rule | Source |\n| --- | --- |\n| Vector | [[cite:{id}\\|p.4]] |");
    let mixed = format!("{table}\n\n[[cite:{id}|p.4]]");
    assert_eq!(crate::tasks::repo::extract_citation_chunk_ids(&mixed), vec![id.clone()]);
    for target in [PreprocessTarget::Markdown, PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst] {
        let doc = preprocess_knowstar_doc(&table, &cites, true, "en-US", target, None);
        assert_eq!(doc.missing_citations, 0);
        assert!(doc.markdown.contains("Linear Algebra"), "{}", doc.markdown);
    }
}

#[test]
fn printed_sources_are_numbered_paragraphs_and_treat_course_text_as_plain_text() {
    let mut cites = sample_citations();
    let c = cites.values_mut().next().unwrap();
    c.snippet = "A **literal**\n![img](asset) <test> $10 | value.".into();
    let citation = format!("[[cite:{}|p.4]]", c.chunk_id);
    let text = format!("{citation} and again {citation}");
    for target in [PreprocessTarget::PandocTypst, PreprocessTarget::PandocDocx] {
        let out = preprocess_knowstar_doc(&text, &cites, true, "en-US", target, None).markdown;
        let (body, refs) = out.split_once("## References").unwrap();
        assert_eq!(body.matches("(#ks_ref1)").count(), 2);
        assert_eq!(refs.matches("{#ks_ref1}").count(), 1);
        assert!(body.contains("[p.4]\u{2060}[1]"));
        assert!(!refs.contains("| --- |"));
        assert_eq!(refs.matches("Linear Algebra").count(), 1);
        assert!(refs.contains("**[1] Linear Algebra · Chapter 1 \\| Vectors · pp. 4–5**"), "{refs}");
        assert!(refs.contains(r"A \*\*literal\*\* !\[img\](asset) \<test\> \$10 \| value."), "{refs}");
    }
    let out = preprocess_knowstar_doc(&text, &cites, true, "zh-CN", PreprocessTarget::PandocTypst, None);
    assert!(out.markdown.contains("第 4–5 页"));
    assert!(out.markdown.contains("::: {.ks-source}"));
}

#[test]
fn primed_signal_indices_are_grouped_without_touching_code_and_links() {
    let text = "本拍 Q′_3、下拍 Q'_{3}^{n+1}。x''_1^2、y‴_3^{n+1}、β″_i。\n\n公式 $Q'_3^{n+1}=D_3$、$x′′_i^2$、$y'''_{j}^{k+1}$。\n\n$$\nQ′_{i}^{k+1}\n$$\n\n`Q'_3 Q'_4` [文件](https://study.test/Q'_3) run_Q'_3.txt\n\n```txt\nQ'_3\n```";
    for target in [
        PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst,
        PreprocessTarget::Markdown, PreprocessTarget::MarkdownZip, PreprocessTarget::ObsidianMarkdown,
    ] {
        let doc = preprocess_knowstar_doc(text, &Default::default(), false, "en-US", target, None);
        for expected in [
            r"本拍 $Q'_{3}$、下拍 $", r"{Q'}_{3}^{n+1}$",
            r"${Q'}_{3}^{n+1}=D_3$", r"{Q'}_{i}^{k+1}",
            r"${x''}_{1}^{2}$", r"${y'''}_{3}^{n+1}$", r"$β''_{i}$",
            r"${x''}_{i}^{2}$", r"${y'''}_{j}^{k+1}$",
            "`Q'_3 Q'_4`", "https://study.test/Q'_3", "run_Q'_3.txt", "```txt\nQ'_3\n```",
        ] {
            assert!(doc.markdown.contains(expected), "{target:?}: {expected} missing from {}", doc.markdown);
        }
    }
}

#[test]
fn citation_excerpt_math_is_typeset_without_trusting_source_markup() {
    let mut cites = sample_citations();
    let c = cites.values_mut().next().unwrap();
    c.section_title = r"输出 Q_3^{n+1}".into();
    c.snippet = concat!(
        r"Q_{3}^{n+1}=\overline{Q′}，N_{OH}=\lvert\frac{I_{OHmax}}{I_{IHmax}}\rvert",
        r"，$x_1^2+y_2$，电压 \(\frac{U}{R}\)。满量程的 1/2^{n}，路径 dir/2^{n}。",
        r" 代码 `z_{a}` main_file.rs | ![link](test) \overline{\input{p}} $15",
    ).into();
    let text = format!("[[cite:{}|p.4]]", c.chunk_id);
    for target in [
        PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst,
        PreprocessTarget::Markdown, PreprocessTarget::MarkdownZip, PreprocessTarget::ObsidianMarkdown,
    ] {
        let doc = preprocess_knowstar_doc(&text, &cites, true, "en-US", target, None);
        let (_, refs) = doc.markdown.split_once("## References").unwrap();
        for expected in [
            r"输出 $Q_{3}^{n+1}$", r"$Q_{3}^{n+1}$=$\overline{Q′}$",
            r"$N_{OH}$=$\lvert\frac{I_{OHmax}}{I_{IHmax}}\rvert$",
            r"$x_1^2+y_2$", r"$\frac{U}{R}$", r"$1/2^{n}$", r"dir/2\^\{n\}",
        ] {
            assert!(refs.contains(expected), "{target:?}: {refs}");
        }
        assert!(!refs.contains(r"$z_{a}$") && !refs.contains(r"$\overline{\input"));
        assert!(!refs.contains("![link]") && refs.contains(r"\|") && refs.contains(r"\$15"));
    }
}

#[test]
fn preprocess_citations_with_and_without_flag() {
    let cites = sample_citations();
    let md = concat!(
        "# Vectors\n\n",
        "Key definition [[cite:ck_11111111-2222-3333-4444-555555555555|p.4]] and missing [[cite:ck_missing|p.9]].\n\n",
        "Inline `[[cite:ck_11111111-2222-3333-4444-555555555555|code]]` and math $x + [[cite:ck_11111111-2222-3333-4444-555555555555|m]]$ untouched.\n\n",
        "```rust\nlet x = \"[[cite:ck_11111111-2222-3333-4444-555555555555|fenced]]\";\n```\n",
    );

    let with_cites = preprocess_knowstar_doc(
        md,
        &cites,
        true,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert_eq!(with_cites.missing_citations, 1);
    assert!(with_cites.warnings.contains(&"missing_citations_omitted".to_string()));
    assert!(with_cites.markdown.contains("Key definition [p.4][1] and missing [p.9]."));
    assert!(with_cites.markdown.contains("## References"));
    assert!(with_cites.markdown.contains("Chapter 1 \\| Vectors"));
    // Protected spans remain untouched
    assert!(with_cites.markdown.contains("Inline `[[cite:ck_11111111-2222-3333-4444-555555555555|code]]`"));
    assert!(with_cites.markdown.contains("$x + [[cite:ck_11111111-2222-3333-4444-555555555555|m]]$"));

    // Without protected spans, zero UUID leakage when citations included or stripped
    let clean_md = "Prose [[cite:ck_11111111-2222-3333-4444-555555555555|p.4]]. Next [[cite:ck_11111111-2222-3333-4444-555555555555|p.5]] word.";
    let out_incl = preprocess_knowstar_doc(
        clean_md,
        &cites,
        true,
        "zh-CN",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(!out_incl.markdown.contains("ck_11111111"));
    assert!(!out_incl.markdown.contains("mat_99999999"));
    assert!(out_incl.markdown.contains("## 参考来源"));

    let out_stripped = preprocess_knowstar_doc(
        clean_md,
        &cites,
        false,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(!out_stripped.markdown.contains("ck_11111111"));
    assert!(!out_stripped.markdown.contains("## References"));
    assert_eq!(out_stripped.markdown.trim(), "Prose. Next word.");
}

#[test]
fn preprocess_callouts_all_five_kinds_and_custom_title() {
    let md = concat!(
        "> [!NOTE] Custom Note Title\n> Body one\n\n",
        "> [!TIP]\n> Body tip\n\n",
        "> [!IMPORTANT] Key Point\n> Body imp\n\n",
        "> [!WARNING]\n> Body warn\n\n",
        "> [!CAUTION] Danger\n> Body caut\n",
    );

    let pandoc_out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::PandocDocx,
        None,
    );
    assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutNote\"}\n**Note — Custom Note Title**\n\nBody one\n:::"));
    assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutTip\"}\n**Tip**\n\nBody tip\n:::"));
    assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutImportant\"}\n**Important — Key Point**"));
    assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutWarning\"}\n**Warning**"));
    assert!(pandoc_out.markdown.contains("::: {custom-style=\"CalloutCaution\"}\n**Caution — Danger**"));

    let md_out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(md_out.markdown.contains("> [!NOTE]\n> **Custom Note Title**\n>\n> Body one"));

    let obs_md = concat!(
        "> [!abstract]- Executive Summary\n> Folded body\n\n",
        "> [!question]+ Open Problem\n> Expanded body\n\n",
        "> [!NOTE] Custom Note Title\n> Body one\n",
    );
    let obs_out = preprocess_knowstar_doc(
        obs_md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::ObsidianMarkdown,
        None,
    );
    assert!(obs_out.markdown.contains("> [!abstract]- Executive Summary\n> Folded body"));
    assert!(obs_out.markdown.contains("> [!question]+ Open Problem\n> Expanded body"));
    assert!(obs_out.markdown.contains("> [!note] Custom Note Title\n> Body one"));
}

#[test]
fn self_check_keeps_entire_worked_answer_inside_the_exported_card() {
    let raw = ":::question\ntype: short_answer\ndifficulty: basic\nstem: |\n  试举例。\n  说明理由。\nanswer: |\n  答案\n\n  $$\n  P=I\n  $$\nexplanation: |\n  先验证。\n\n  1. 非零\n  2. 线性无关\n:::\n";
    for target in [PreprocessTarget::MarkdownZip, PreprocessTarget::Markdown, PreprocessTarget::ObsidianMarkdown] {
        let doc = preprocess_knowstar_doc(raw, &HashMap::new(), true, "zh-CN", target, None);
        let md = doc.markdown.trim();
        assert!(md.lines().all(|line| line.starts_with('>')), "{md}");
        assert!(md.contains("> $$\n> P=I\n> $$"));
        assert!(md.contains("> 2. 线性无关"));
        assert!(md.contains("简答题") && md.contains("基础"));
    }
    let doc = preprocess_knowstar_doc(raw, &HashMap::new(), false, "en-US", PreprocessTarget::PandocDocx, None);
    assert!(doc.markdown.contains("Short answer") && doc.markdown.contains("Basic"));
    assert!(doc.markdown.contains("$$\nP=I\n$$"));
}

#[test]
fn print_self_checks_keep_work_and_group_solutions_before_sources() {
    let cites = sample_citations();
    let id = cites.keys().next().unwrap();
    let raw = format!(concat!(
        ":::question\nstem: First?\noptions:\n  - Yes\n  - No\nanswer: Correct\n",
        "explanation: |\n  1. Step one\n  2. Check [[cite:{}|p.4]]\n:::\n\n",
        ":::question\nstem: Reflect on this.\n:::\n\n",
        "```ks-question\n{{\"stem\":\"Second?\",\"explanation\":\"$$x=1$$\"}}\n```\n\n",
        "```md\n:::question\nstem: Literal\nanswer: Keep me\n:::\n```\n\n",
        "End [[cite:{}|p.4]]",
    ), id, id);
    for target in [PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst] {
        let out = preprocess_knowstar_doc(&raw, &cites, true, "en-US", target, None);
        let (body, key) = out.markdown.split_once("## Answer key {.ks-answer-key}").unwrap();
        assert!(body.contains("[Question 1]") && body.contains("- Yes\n- No"));
        assert!(body.contains("Reflect on this.") && body.contains("[Question 2]"));
        assert!(body.contains("answer: Keep me") && body.contains("End [[p.4]\u{2060}[1]](#ks_ref1)"));
        assert!(!body.contains("Correct") && !body.contains("Step one") && !body.contains("x=1"));
        let (key, refs) = key.split_once("## References").unwrap();
        let (first, second) = key.split_once("### Question 2").unwrap();
        assert!(first.contains("### Question 1") && first.contains("Correct"));
        assert!(first.contains("1. Step one\n2. Check [[p.4]\u{2060}[1]](#ks_ref1)"));
        assert!(second.contains("$$x=1$$") && !second.contains("Question 3"));
        assert_eq!(refs.matches("Linear Algebra").count(), 1);
        let zh = preprocess_knowstar_doc(&raw, &cites, false, "zh-CN", target, None);
        assert!(zh.markdown.contains("## 参考答案与解析 {.ks-answer-key}"));
        assert!(zh.markdown.contains("### 练习题 2"));
        let prompt = ":::question\nstem: Your notes?\nanswer: ''\n:::\n";
        let no_key = preprocess_knowstar_doc(prompt, &cites, false, "en-US", target, None);
        assert!(!no_key.markdown.contains("ks-answer-key"));
        assert!(no_key.markdown.contains(".ks-prompt "));
    }
}

#[test]
fn preprocess_questions_json_and_yaml_and_mermaid() {
    let md = concat!(
        "```ks-question\n{\"stem\":\"What is 1+1?\",\"options\":[\"1\",\"2\"],\"answer\":\"2\",\"explanation\":\"Basic math\"}\n```\n\n",
        ":::question\nstem: Define rank\noptions:\n  - A. Row space dim\n  - B. Zero\nanswer: A\n:::\n\n",
        "```mermaid\ngraph TD;\nA-->B;\n```\n",
    );

    let out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::PandocTypst,
        None,
    );
    assert!(out.markdown.contains("What is 1+1?"));
    assert!(out.markdown.contains("Define rank"));
    assert!(out.markdown.contains("Mermaid Diagram (Source)"));
    assert!(out.warnings.contains(&"question_rendered_as_card".to_string()));
    assert!(out.warnings.contains(&"mermaid_kept_as_source".to_string()));
}

#[test]
fn preprocess_collects_bounded_assets_and_blocks_traversal() {
    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let inside_img = root.path().join("slide_1.png");
    let outside_img = outside.path().join("secret.png");
    std::fs::write(&inside_img, VALID_1X1_PNG).unwrap();
    std::fs::write(&outside_img, VALID_1X1_PNG).unwrap();

    let md = format!(
        "![Inside]({})\n![Outside]({})\n",
        inside_img.display(),
        outside_img.display()
    );
    let out = preprocess_knowstar_doc(
        &md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::MarkdownZip,
        Some(root.path()),
    );
    assert_eq!(out.assets.len(), 1);
    assert_eq!(out.assets[0].archive_rel_path, "assets/1_slide_1.png");
    assert!(out.markdown.contains("![Inside](assets/1_slide_1.png)"));
    assert!(!out.markdown.contains(&outside_img.to_string_lossy().into_owned()));
    assert!(out.warnings.contains(&"asset_skipped".to_string()));
}

#[test]
fn preprocess_single_line_and_multiline_display_math_trailing_citations() {
    let cites = sample_citations();
    let ck = "ck_11111111-2222-3333-4444-555555555555";
    let md = format!(
        "$$a^2 + b^2 = c^2$$ [[cite:{ck}|p.12]]\n\n$$\nx^2\n$$ [[cite:{ck}|p.13]]\n"
    );

    let with_cites = preprocess_knowstar_doc(
        &md,
        &cites,
        true,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(
        !with_cites.markdown.contains("ck_11111111"),
        "must not leak raw chunk UUID: {}",
        with_cites.markdown
    );
    assert!(with_cites.markdown.contains("$$\na^2 + b^2 = c^2\n$$\n[p.12][1]"));
    assert!(with_cites.markdown.contains("$$\nx^2\n$$\n[p.13][1]"));
    assert!(with_cites.markdown.contains("## References"));

    let without_cites = preprocess_knowstar_doc(
        &md,
        &cites,
        false,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(
        !without_cites.markdown.contains("ck_11111111"),
        "must not leak raw chunk UUID when include_citations=false: {}",
        without_cites.markdown
    );
    assert!(without_cites.markdown.contains("$$\na^2 + b^2 = c^2\n$$\n"));
    assert!(without_cites.markdown.contains("$$\nx^2\n$$\n"));
    assert!(!without_cites.markdown.contains("## References"));
}

#[test]
fn preprocess_callout_fenced_code_preserves_literal_citations() {
    let cites = sample_citations();
    let ck = "ck_11111111-2222-3333-4444-555555555555";
    let md = format!(
        "> [!NOTE] Snippet\n> ```rust\n> let s = \"[[cite:{ck}|p.14]]\";\n> ```\n> Outside [[cite:{ck}|p.15]].\n"
    );

    let out = preprocess_knowstar_doc(
        &md,
        &cites,
        true,
        "en-US",
        PreprocessTarget::PandocDocx,
        None,
    );
    assert!(out.markdown.contains(&format!("let s = \"[[cite:{ck}|p.14]]\";")));
    assert!(out.markdown.contains("Outside [[p.15]\u{2060}[1]](#ks_ref1)."));
}

#[test]
fn preprocess_nonexistent_asset_root_fails_closed() {
    let img_dir = tempdir().unwrap();
    let img = img_dir.path().join("figure.png");
    std::fs::write(&img, b"PNGDATA").unwrap();

    let missing_root = img_dir.path().join("does_not_exist");
    let md = format!("![Fig]({})\n", img.display());
    let out = preprocess_knowstar_doc(
        &md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::Markdown,
        Some(&missing_root),
    );
    assert!(out.assets.is_empty());
    assert!(out.warnings.contains(&"asset_skipped".to_string()));
    assert_eq!(out.markdown.trim(), "[Fig]");
}

#[test]
fn preprocess_markdown_strips_verbatim_prefix_and_pandoc_uses_rel_path() {
    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let root = tempdir().unwrap();
    let img = root.path().join("diagram.png");
    std::fs::write(&img, VALID_1X1_PNG).unwrap();
    let md = format!("![Diagram]({})\n", img.display());

    let md_out = preprocess_knowstar_doc(
        &md,
        &HashMap::new(),
        true,
        "en-US",
        PreprocessTarget::Markdown,
        Some(root.path()),
    );
    assert!(!md_out.markdown.contains(r"\\?\"));

    for target in [PreprocessTarget::PandocDocx, PreprocessTarget::PandocTypst] {
        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            true,
            "en-US",
            target,
            Some(root.path()),
        );
        assert!(out.markdown.contains("![Diagram](assets/1_diagram.png)"));
    }
}

#[test]
fn preprocess_unresolvable_missing_and_directory_images_fallback_to_alt() {
    let data_dir = tempdir().unwrap();
    let valid_data_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    let md = format!(
        concat!(
            "![MissingWin](C:\\nonexistent\\missing.png)\n",
            "![MissingFwd](C:/nonexistent/missing.png)\n",
            "![RelWin](..\\outside\\secret.png)\n",
            "![RelFwd](../outside/secret.png)\n",
            "![Dir]({})\n",
            "![](C:\\nonexistent\\empty_alt.png)\n",
            "![Remote](https://example.com/a.png)\n",
            "![Anchor](#anchor)\n",
            "![InlineInvalid](data:image/png;base64,AAAA)\n",
            "![InlineValid]({})\n",
        ),
        data_dir.path().display(),
        valid_data_png,
    );

    for root in [Some(data_dir.path()), None] {
        for target in [
            PreprocessTarget::Markdown,
            PreprocessTarget::MarkdownZip,
            PreprocessTarget::ObsidianMarkdown,
            PreprocessTarget::PandocDocx,
            PreprocessTarget::PandocTypst,
        ] {
            let out = preprocess_knowstar_doc(
                &md,
                &HashMap::new(),
                false,
                "en-US",
                target,
                root,
            );
            assert!(out.assets.is_empty());
            assert!(out.warnings.contains(&"asset_skipped".to_string()));
            assert!(out.markdown.contains("[MissingWin]"));
            assert!(out.markdown.contains("[MissingFwd]"));
            assert!(out.markdown.contains("[RelWin]"));
            assert!(out.markdown.contains("[RelFwd]"));
            assert!(out.markdown.contains("[Dir]"));
            assert!(!out.markdown.contains("missing.png"));
            assert!(!out.markdown.contains("secret.png"));
            assert!(!out.markdown.contains("empty_alt.png"));
            assert!(!out.markdown.contains("![Dir]"));
            assert!(out.markdown.contains(&format!("![InlineValid]({valid_data_png})")));
            match target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    assert!(out.markdown.contains("![Remote](https://example.com/a.png)"));
                    assert!(out.markdown.contains("![Anchor](#anchor)"));
                    assert!(out.markdown.contains("![InlineInvalid](data:image/png;base64,AAAA)"));
                }
                PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                    assert!(!out.markdown.contains("https://example.com/a.png"));
                    assert!(out.markdown.contains("[Remote]"));
                    assert!(!out.markdown.contains("(#anchor)"));
                    assert!(out.markdown.contains("[Anchor]"));
                    assert!(!out.markdown.contains("data:image/png;base64,AAAA"));
                    assert!(out.markdown.contains("[InlineInvalid]"));
                }
            }
        }
    }
}

#[tokio::test]
async fn preprocess_empty_image_dest_degrades_to_alt_and_compiles_typst_pdf() {
    use crate::export::discovery::{resolve_pandoc, resolve_typst};
    use crate::export::docx::export_docx;
    use crate::export::pdf::export_pdf;
    use crate::export::ExportFormat;
    use crate::settings::AppSettings;

    let md = concat!(
        "# Title with \"quotes\" #hash $math$ [brackets]\n\n",
        "Empty: ![alt]()\n\n",
        "Angle: ![ang](<> \"t\")\n\n",
        "Special Alt: ![Quote \"x\" #2 $y$ [z]]()\n\n",
        "Nameless: ![]()\n",
    );

    for target in [
        PreprocessTarget::Markdown,
        PreprocessTarget::MarkdownZip,
        PreprocessTarget::PandocDocx,
        PreprocessTarget::PandocTypst,
    ] {
        let out = preprocess_knowstar_doc(md, &HashMap::new(), false, "en-US", target, None);
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert!(out.markdown.contains("[alt]"));
        assert!(out.markdown.contains("[ang]"));
        assert!(out.markdown.contains("[Quote \"x\" #2 $y$ [z]]"));
        assert!(!out.markdown.contains("![alt]()"));
        assert!(!out.markdown.contains("![ang]"));
        assert!(!out.markdown.contains("![]()"));
    }

    let settings = AppSettings::default();
    if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
        if std::env::var_os("CI").is_some() {
            return;
        }
        panic!("both pandoc and typst must be available locally to run real PDF/DOCX export test");
    }

    let dir = tempdir().unwrap();
    let doc_title = "Special \"Title\" #1 $x$ [Bracket]";

    let out_pdf = dir.path().join("empty_img_special.pdf");
    let pdf_res = export_pdf(
        doc_title,
        md,
        &HashMap::new(),
        false,
        "en-US",
        &out_pdf,
        1,
        &settings,
        None,
        None,
    )
    .await
    .expect("export_pdf must compile when image destination is empty");
    assert_eq!(pdf_res.format, ExportFormat::Pdf);
    assert!(pdf_res.warnings.contains(&"asset_skipped".to_string()));
    let pdf_bytes = std::fs::read(&out_pdf).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let out_docx = dir.path().join("empty_img_special.docx");
    let docx_res = export_docx(
        md,
        &HashMap::new(),
        false,
        "en-US",
        &out_docx,
        1,
        &settings,
        None,
        None,
    )
    .await
    .expect("export_docx must succeed when image destination is empty");
    assert_eq!(docx_res.format, ExportFormat::Docx);
    assert!(docx_res.warnings.contains(&"asset_skipped".to_string()));
    assert!(std::fs::metadata(&out_docx).unwrap().len() > 0);
}

#[test]
fn normalize_knowstar_markdown_fixes_latex_delimiters_citations_mermaid_and_control_chars() {
    let raw = concat!(
        "将 \\(N\\) 点分解为 \\(N/2\\) 点 $\\left[[cite:ck1|p.4]\\right]$。\n\n",
        "\\[\nN=2^M\n\\]\n\n",
        "> \\[\n> x=[1,2]\n> \\]\n\n",
        "```\nflowchart TD\nA --> B\n```\n\n",
        "Inline code `\\(literal\\)` and math $x + [[cite:fake|p.2]]$.\n",
        "Corrupted: $\x0crac{N}{2}$ and $\x08eta$ and $a\times b$."
    );
    let norm = normalize_knowstar_markdown(raw);
    assert!(norm.contains("将 $N$ 点分解为 $N/2$ 点 [[cite:ck1|p.4]]。"));
    assert!(norm.contains("$$\nN=2^M\n$$"));
    assert!(norm.contains("> $$\n> x=[1,2]\n> $$"));
    assert!(norm.contains("```mermaid\nflowchart TD"));
    assert!(norm.contains("`\\(literal\\)`"));
    assert!(norm.contains("$x + [[cite:fake|p.2]]$"));
    assert!(norm.contains("$\\frac{N}{2}$"));
    assert!(norm.contains("$\\beta$"));
    assert!(norm.contains("$a\\times b$"));
}

#[test]
fn normalize_knowstar_markdown_rescues_standalone_citations_and_list_indented_display_math() {
    let raw = concat!(
        "Standalone $[[cite:ck1|p.4]]$ and bare $[[cite:ck2]]$ but keep $x + [[cite:fake|p.2]]$ and $[[cite:a|1]] + [[cite:b|2]]$ and $[[cite:]]$.\n\n",
        "- \\[\n  a^2 + b^2 = c^2\n  \\]\n\n",
        "1. \\[\n   E = mc^2\n   \\]\n\n",
        "> - \\[\n>   y = mx + b\n>   \\]\n\n",
        "- \\[ z = 1 \\]\n",
        "Keep \\not and \\nothing untouched."
    );
    let norm = normalize_knowstar_markdown(raw);
    assert!(norm.contains("Standalone [[cite:ck1|p.4]] and bare [[cite:ck2]]"));
    assert!(norm.contains("$x + [[cite:fake|p.2]]$"));
    assert!(norm.contains("$[[cite:a|1]] + [[cite:b|2]]$"));
    assert!(norm.contains("$[[cite:]]$"));
    assert!(norm.contains("- $$\n  a^2 + b^2 = c^2\n  $$"));
    assert!(norm.contains("1. $$\n   E = mc^2\n   $$"));
    assert!(norm.contains("> - $$\n>   y = mx + b\n>   $$"));
    assert!(norm.contains("- $$z = 1$$"));
    assert!(norm.contains("Keep \\not and \\nothing untouched."));
}

#[test]
fn normalize_knowstar_markdown_preserves_closing_math_operators_fences_and_lazy_list_indent() {
    assert_eq!(
        normalize_knowstar_markdown("- \\[\n  a = b\n  + c \\]"),
        "- $$\n  a = b\n  + c\n  $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("- \\[\n  a = b\n  - c \\]"),
        "- $$\n  a = b\n  - c\n  $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("1. \\[\n   a = b\n   + 1.5 \\]"),
        "1. $$\n   a = b\n   + 1.5\n   $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("> - \\[\n>   a = b\n> - c \\]"),
        "> - $$\n>   a = b\n>   - c\n>   $$"
    );

    let unclosed_before_fence = "- \\[\n  x = 1\n\n```tex\n\\]\n```";
    assert_eq!(
        normalize_knowstar_markdown(unclosed_before_fence),
        unclosed_before_fence
    );

    let unclosed_before_tilde = "\\[\n  x = 1\n\n~~~tex\n\\]\n~~~";
    assert_eq!(
        normalize_knowstar_markdown(unclosed_before_tilde),
        unclosed_before_tilde
    );

    let math_inside_fence = "```tex\n\\[\nx = 1\n\\]\n```";
    assert_eq!(normalize_knowstar_markdown(math_inside_fence), math_inside_fence);

    assert_eq!(
        normalize_knowstar_markdown("- \\[\na^2 + b^2 = c^2\n\\]"),
        "- $$\n  a^2 + b^2 = c^2\n  $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("1. \\[\nE = mc^2\n\\]"),
        "1. $$\n   E = mc^2\n   $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("> - \\[\n> y = mx + b\n> \\]"),
        "> - $$\n>   y = mx + b\n>   $$"
    );
    assert_eq!(
        normalize_knowstar_markdown("- \\[\n  a^2 + b^2 = c^2\n  \\]"),
        "- $$\n  a^2 + b^2 = c^2\n  $$"
    );
}

#[test]
fn repair_json_latex_control_chars_skips_fenced_and_tab_indented_code_blocks() {
    let tab_block = "Text:\n\n\tlet x = 1\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
    assert_eq!(repair_json_latex_control_chars(tab_block), tab_block);
    assert_eq!(normalize_knowstar_markdown(tab_block), tab_block);

    let leading_tab_no_blank = "Text:\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
    assert_eq!(
        repair_json_latex_control_chars(leading_tab_no_blank),
        leading_tab_no_blank
    );

    let mixed = concat!(
        "Line 1\r\n",
        "Prose $\x0crac{1}{2}$, $\x08eta$, $a\times b$, $\text{ok}$, $x\to y$, $\rho$, $\right$ and \\not \\nothing \\\\nothing.\n\n",
        "```python\n\tlet x = 1\n\tand y = 2\n\tbad = \"\x0crac\"\n```\n\n",
        "~~~sh\n\tand z = 3\n~~~"
    );
    let repaired = repair_json_latex_control_chars(mixed);
    assert!(repaired.contains("Line 1\r\n"));
    assert!(repaired.contains(
        "Prose $\\frac{1}{2}$, $\\beta$, $a\\times b$, $\\text{ok}$, $x\\to y$, $\\rho$, $\\right$ and \\not \\nothing \\\\nothing."
    ));
    assert!(repaired.contains("```python\n\tlet x = 1\n\tand y = 2\n\tbad = \"\x0crac\"\n```"));
    assert!(repaired.contains("~~~sh\n\tand z = 3\n~~~"));
}

#[test]
fn preprocess_validates_reference_style_images_and_preserves_reference_links() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let bmp_path = data_dir.join("ref_bmp.bmp");
    std::fs::write(&bmp_path, super::super::image_util::test_helpers::sample_2x2_bmp())
        .unwrap();

    let bad_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1:9/x.png"/></svg>"#);
    let good_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#);

    let md = format!(
        concat!(
            "Missing asset: ![MissingRef][miss]\n\n",
            "Bad SVG ref: ![BadSvg][badsvg]\n\n",
            "Good SVG ref: ![GoodSvg][goodsvg]\n\n",
            "Local BMP ref: ![LocalBmp][bmpref]\n\n",
            "Collapsed ref: ![bmpref][]\n\n",
            "Normal ref link: [Visit Docs][docs]\n\n",
            "[miss]: assets/nonexistent.png\n",
            "[badsvg]: data:image/svg+xml;base64,{}\n",
            "[goodsvg]: data:image/svg+xml;base64,{}\n",
            "[bmpref]: {}\n",
            "[docs]: https://example.com/docs\n",
        ),
        bad_svg,
        good_svg,
        bmp_path.display(),
    );

    let out = preprocess_knowstar_doc(
        &md,
        &HashMap::new(),
        false,
        "en-US",
        PreprocessTarget::PandocTypst,
        Some(&data_dir),
    );

    assert!(out.warnings.contains(&"asset_skipped".to_string()));
    assert!(out.markdown.contains("Missing asset: [MissingRef]"));
    assert!(out.markdown.contains("Bad SVG ref: [BadSvg]"));
    assert!(!out.markdown.contains("![MissingRef]"));
    assert!(!out.markdown.contains("![BadSvg]"));
    assert!(!out.markdown.contains("![GoodSvg][goodsvg]"));
    assert!(out.markdown.contains("Normal ref link: [Visit Docs][docs]"));
    assert!(out.markdown.contains("[docs]: https://example.com/docs"));
    // Valid SVG and transcoded BMP must both be staged in assets/
    assert_eq!(out.assets.len(), 2);
    assert!(out.assets.iter().any(|a| a.archive_rel_path.ends_with("_inline.svg")));
    assert!(out.assets.iter().any(|a| a.archive_rel_path.ends_with(".png")));
}

#[test]
fn preprocess_blocks_non_image_and_corrupt_local_files_across_all_targets() {
    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    let dir = tempdir().unwrap();
    let db_file = dir.path().join("ks.db");
    let log_file = dir.path().join("sidecar.log");
    let disguised_png = dir.path().join("fake.db");
    let corrupt_png = dir.path().join("corrupt.png");
    let valid_png = dir.path().join("valid.png");
    std::fs::write(&db_file, b"SQLite format 3\x00SECRET").unwrap();
    std::fs::write(&log_file, b"2026 log line").unwrap();
    std::fs::write(&disguised_png, VALID_1X1_PNG).unwrap();
    std::fs::write(&corrupt_png, b"corrupt-png-bytes").unwrap();
    std::fs::write(&valid_png, VALID_1X1_PNG).unwrap();

    let md = format!(
        "![Db]({})\n![Log]({})\n![Disguised]({})\n![Corrupt]({})\n![Valid]({})\n",
        db_file.display(),
        log_file.display(),
        disguised_png.display(),
        corrupt_png.display(),
        valid_png.display(),
    );

    for target in [
        PreprocessTarget::Markdown,
        PreprocessTarget::MarkdownZip,
        PreprocessTarget::PandocDocx,
        PreprocessTarget::PandocTypst,
    ] {
        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            false,
            "en-US",
            target,
            Some(dir.path()),
        );
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert!(out.markdown.contains("[Db]"));
        assert!(out.markdown.contains("[Log]"));
        assert!(out.markdown.contains("[Disguised]"));
        assert!(out.markdown.contains("[Corrupt]"));
        assert!(!out.markdown.contains("ks.db"));
        assert!(!out.markdown.contains("sidecar.log"));
        assert!(!out.markdown.contains("fake.db"));
        assert!(!out.markdown.contains("corrupt.png"));
        assert_eq!(out.assets.len(), 1, "only valid.png should be collected for {target:?}");
        assert_eq!(out.assets[0].archive_rel_path, "assets/1_valid.png");
    }
}

#[test]
fn preprocess_intercepts_inline_and_block_html_img_tags_across_all_targets() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let ok_img = root.path().join("ok.png");
    let secret_img = outside.path().join("secret.png");
    let db_file = root.path().join("ks.db");
    std::fs::write(&ok_img, VALID_1X1_PNG).unwrap();
    std::fs::write(&secret_img, VALID_1X1_PNG).unwrap();
    std::fs::write(&db_file, b"SQLite format 3\x00SECRET").unwrap();

    let evil_svg = STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><iframe src="http://127.0.0.1"/></foreignObject></svg>"#);

    let md = format!(
        concat!(
            "Inline remote: <img src=\"&#x68;ttps://evil.example/track.png\" alt=\"Track > 1\" />\n\n",
            "<div>\n  <img\n    src=\"{}\"\n    alt=\"OutsideBlock\" />\n</div>\n\n",
            "<figure><img src=\"{}\" alt=\"DbBlock\"/></figure>\n\n",
            "Evil SVG: <img src=\"data:image/svg+xml;base64,{}\" alt=\"EvilSvgHtml\">\n\n",
            "Allowed: <img src=\"{}\" alt=\"OkHtml\" />\n",
        ),
        secret_img.display(),
        db_file.display(),
        evil_svg,
        ok_img.display(),
    );

    for target in [
        PreprocessTarget::Markdown,
        PreprocessTarget::MarkdownZip,
        PreprocessTarget::PandocDocx,
        PreprocessTarget::PandocTypst,
    ] {
        let out = preprocess_knowstar_doc(
            &md,
            &HashMap::new(),
            false,
            "en-US",
            target,
            Some(root.path()),
        );
        assert!(out.warnings.contains(&"asset_skipped".to_string()));
        assert!(!out.markdown.to_ascii_lowercase().contains("<img"));
        assert!(!out.markdown.contains("evil.example"));
        assert!(!out.markdown.contains("secret.png"));
        assert!(!out.markdown.contains("ks.db"));
        assert!(!out.markdown.contains(&evil_svg));
        assert!(out.markdown.contains("[Track > 1]"));
        assert!(out.markdown.contains("[OutsideBlock]"));
        assert!(out.markdown.contains("[DbBlock]"));
        assert!(out.markdown.contains("[EvilSvgHtml]"));
        assert_eq!(out.assets.len(), 1);
        assert_eq!(out.assets[0].archive_rel_path, "assets/1_ok.png");
    }
}

#[test]
fn normalize_knowstar_markdown_closes_unclosed_display_math_and_escapes_currency() {
    let md = concat!(
        "$$\n",
        "x^2 + y^2 = z^2\n",
        "## 第二章 成本分析\n\n",
        "API 成本从 $10美元 或 $50 美元 降至 $0.14/百万 token（$0.14 /百万 token，约 $20 USD），同时保持 $E = mc^2$ 正确渲染。\n"
    );
    let norm = normalize_knowstar_markdown(md);
    assert!(norm.contains("x^2 + y^2 = z^2\n$$\n## 第二章 成本分析"));
    assert!(norm.contains("\\$10美元"));
    assert!(norm.contains("\\$50 美元"));
    assert!(norm.contains("\\$0.14/百万"));
    assert!(norm.contains("\\$0.14 /百万"));
    assert!(norm.contains("\\$20 USD"));
    assert!(norm.contains("$E = mc^2$"));
}

#[test]
fn preprocess_resolves_relative_image_paths_against_allowed_asset_root_and_blocks_traversal() {
    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    let outer = tempdir().unwrap();
    let data_dir = outer.path().join("knowstar_data");
    let mat_dir = data_dir.join("materials");
    std::fs::create_dir_all(&mat_dir).unwrap();
    std::fs::write(mat_dir.join("sample_diagram.png"), VALID_1X1_PNG).unwrap();
    std::fs::write(outer.path().join("outside_secret.png"), VALID_1X1_PNG).unwrap();

    let md = concat!(
        "![Inside](materials/sample_diagram.png)\n\n",
        "![Escape](../outside_secret.png)\n\n",
        "$$ unclosed_formula\n",
        "![AfterUnclosed](../outside_secret.png)\n",
    );

    let out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        false,
        "zh-CN",
        PreprocessTarget::MarkdownZip,
        Some(&data_dir),
    );

    assert_eq!(out.assets.len(), 1);
    assert_eq!(out.assets[0].archive_rel_path, "assets/1_sample_diagram.png");
    assert!(out.markdown.contains("![Inside](assets/1_sample_diagram.png)"));
    assert!(out.markdown.contains("[Escape]"));
    assert!(out.markdown.contains("[AfterUnclosed]"));
    assert!(!out.markdown.contains("outside_secret.png"));
    assert!(out.warnings.contains(&"asset_skipped".to_string()));
}

#[test]
fn preprocess_handles_multibyte_utf8_image_targets_without_panicking() {
    let md = "![图解](图表.png)\n\n![属](属性)\n\n![边界](a图表)\n";
    let out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        false,
        "zh-CN",
        PreprocessTarget::Markdown,
        None,
    );
    assert!(out.warnings.contains(&"asset_skipped".to_string()));
    assert!(out.markdown.contains("[图解]"));
    assert!(out.markdown.contains("[属]"));
    assert!(out.markdown.contains("[边界]"));
}

#[test]
fn normalize_knowstar_markdown_handles_chebyshev_parity_asymmetric_inline_and_boundaries() {
    let doc = concat!(
        "$$ a = b\n$$\n\n",
        "$$\n",
        "P\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2} $$ 证明思路 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$ 结合 $P(A)=1-P(\\bar{A})$ 导出 [[cite:ck_1|p.42]]。\n\n",
        "$$ c = d\n+ e $$\n\n",
        "$$\nformula\n$$ [[cite:ck_1|p.4]]\n\n",
        "$$ E = mc^2 $$ [[cite:ck_1|p.6]]\n\n",
        "$$\na^2 + b^2 = c^2\n\n下一段正文\n\n",
        "非对称 $x = 1$$ 之后 $y = 2$ 以及 $$u = 3$ 之后 $v = 4$。\n\n",
        "```tex\n$$\nP $$ text\n```\n",
    );

    let norm = normalize_knowstar_markdown(doc);
    assert!(norm.contains("$$\na = b\n$$"));
    assert!(norm.contains(
        "$$\nP\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2}\n$$\n证明思路 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$ 结合 $P(A)=1-P(\\bar{A})$ 导出 [[cite:ck_1|p.42]]。"
    ));
    assert!(norm.contains("$$\nc = d\n+ e\n$$"));
    assert!(norm.contains("$$\nformula\n$$\n[[cite:ck_1|p.4]]"));
    assert!(norm.contains("$$\nE = mc^2\n$$\n[[cite:ck_1|p.6]]"));
    assert!(norm.contains("$$\na^2 + b^2 = c^2\n$$\n\n下一段正文"));
    assert!(norm.contains("非对称 $x = 1$ 之后 $y = 2$ 以及 $u = 3$ 之后 $v = 4$。"));
    assert!(norm.contains("```tex\n$$\nP $$ text\n```"));
}

#[test]
fn sanitize_latex_math_for_pandoc_typst_separates_scripts_rewrites_bm_and_skips_text_and_code() {
    let md = concat!(
        "Inline $x_k = \\frac{(-1)^k 2^k}{k},\\quad p_k = 1 / 2^k$ and $(-1)^{k} 2^k + (-1)^n n^2 + (-1)^k \\alpha_k + f(x)_i y_i + (-1)^2 2^k$.\n\n",
        "Macros $\\bm{w}^T \\mathbbm{1}$ and text $\\text{a^k 2 and \\bm{z}} + \\mathrm{x^k 2}$.\n\n",
        "Inline code `$(-1)^k 2^k$` untouched.\n\n",
        "```tex\n$(-1)^k 2^k + \\bm{x}$\n```\n",
    );

    let out = preprocess_knowstar_doc(
        md,
        &HashMap::new(),
        false,
        "en-US",
        PreprocessTarget::PandocTypst,
        None,
    );

    assert!(out.markdown.contains("(-1)^k{} 2^k"));
    assert!(out.markdown.contains("(-1)^{k}{} 2^k"));
    assert!(out.markdown.contains("(-1)^n{} n^2"));
    assert!(out.markdown.contains("(-1)^k{} \\alpha_k"));
    assert!(out.markdown.contains("f(x)_i{} y_i"));
    assert!(out.markdown.contains("(-1)^2{} 2^k"));
    assert!(out.markdown.contains("$\\boldsymbol{w}^T{} \\mathbb{1}$"));
    assert!(out.markdown.contains("\\text{a^k 2 and \\bm{z}}"));
    assert!(out.markdown.contains("\\mathrm{x^k 2}"));
    assert!(out.markdown.contains("`$(-1)^k 2^k$`"));
    assert!(out.markdown.contains("```tex\n$(-1)^k 2^k + \\bm{x}$\n```"));
}
