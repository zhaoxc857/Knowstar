use std::collections::HashMap;

pub struct BuiltinSkillAsset {
    pub slug: &'static str,
    pub yaml: &'static str,
    pub templates: &'static [(&'static str, &'static str)],
}

pub const SHARED_DETAIL_PARTIALS: &[(&str, &str)] = &[
    (
        "_shared/detail/brief.zh-CN.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/brief.zh-CN.md"
        )),
    ),
    (
        "_shared/detail/brief.en-US.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/brief.en-US.md"
        )),
    ),
    (
        "_shared/detail/standard.zh-CN.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/standard.zh-CN.md"
        )),
    ),
    (
        "_shared/detail/standard.en-US.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/standard.en-US.md"
        )),
    ),
    (
        "_shared/detail/deep.zh-CN.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/deep.zh-CN.md"
        )),
    ),
    (
        "_shared/detail/deep.en-US.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/detail/deep.en-US.md"
        )),
    ),
];

pub const SHARED_FORMAT_PARTIALS: &[(&str, &str)] = &[
    (
        "_shared/format/ks-doc.zh-CN.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/format/ks-doc.zh-CN.md"
        )),
    ),
    (
        "_shared/format/ks-doc.en-US.md",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/_shared/format/ks-doc.en-US.md"
        )),
    ),
];

pub const BUILTIN_SKILLS: &[BuiltinSkillAsset] = &[
    BuiltinSkillAsset {
        slug: "ks.learn.extract-kp",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/extract-kp/skill.yaml"
        )),
        templates: &[
            (
                "prompts/extract.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/extract-kp/prompts/extract.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/extract.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/extract-kp/prompts/extract.en-US.md.j2"
                )),
            ),
            (
                "prompts/reduce.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/extract-kp/prompts/reduce.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/reduce.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/extract-kp/prompts/reduce.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.learn.lecture-notes",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/lecture-notes/skill.yaml"
        )),
        templates: &[
            (
                "prompts/lecture.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/lecture-notes/prompts/lecture.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/lecture.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/lecture-notes/prompts/lecture.en-US.md.j2"
                )),
            ),
            (
                "prompts/fact-check.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/lecture-notes/prompts/fact-check.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/fact-check.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/lecture-notes/prompts/fact-check.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.preview.guide",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/preview-guide/skill.yaml"
        )),
        templates: &[
            (
                "prompts/guide.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-guide/prompts/guide.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/guide.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-guide/prompts/guide.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.preview.prereq-check",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/preview-prereq-check/skill.yaml"
        )),
        templates: &[
            (
                "prompts/analyze.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-prereq-check/prompts/analyze.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/analyze.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-prereq-check/prompts/analyze.en-US.md.j2"
                )),
            ),
            (
                "prompts/render.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-prereq-check/prompts/render.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/render.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-prereq-check/prompts/render.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.preview.diagnostic-quiz",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/preview-diagnostic-quiz/skill.yaml"
        )),
        templates: &[
            (
                "prompts/quiz.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-diagnostic-quiz/prompts/quiz.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/quiz.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/preview-diagnostic-quiz/prompts/quiz.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.practice.generate",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/practice-generate/skill.yaml"
        )),
        templates: &[
            (
                "prompts/generate.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-generate/prompts/generate.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/generate.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-generate/prompts/generate.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.practice.transfer-challenge",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/transfer-challenge/skill.yaml"
        )),
        templates: &[
            (
                "prompts/generate.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/transfer-challenge/prompts/generate.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/generate.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/transfer-challenge/prompts/generate.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.practice.parse-exam",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/practice-parse-exam/skill.yaml"
        )),
        templates: &[
            (
                "prompts/parse.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-parse-exam/prompts/parse.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/parse.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-parse-exam/prompts/parse.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.practice.grade-subjective",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/practice-grade-subjective/skill.yaml"
        )),
        templates: &[
            (
                "prompts/grade.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-grade-subjective/prompts/grade.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/grade.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/practice-grade-subjective/prompts/grade.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.mistakes.classify",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/mistakes-classify/skill.yaml"
        )),
        templates: &[
            (
                "prompts/classify.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/mistakes-classify/prompts/classify.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/classify.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/mistakes-classify/prompts/classify.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.mistakes.variant",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/mistakes-variant/skill.yaml"
        )),
        templates: &[
            (
                "prompts/variant.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/mistakes-variant/prompts/variant.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/variant.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/mistakes-variant/prompts/variant.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.review.cram-sheet",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/review-cram-sheet/skill.yaml"
        )),
        templates: &[
            (
                "prompts/cram.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-cram-sheet/prompts/cram.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/cram.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-cram-sheet/prompts/cram.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.review.study-guide",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/review-study-guide/skill.yaml"
        )),
        templates: &[
            (
                "prompts/unit.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/unit.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/unit.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/unit.en-US.md.j2"
                )),
            ),
            (
                "prompts/fact-check.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/fact-check.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/fact-check.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/fact-check.en-US.md.j2"
                )),
            ),
            (
                "prompts/overview.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/overview.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/overview.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-study-guide/prompts/overview.en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinSkillAsset {
        slug: "ks.review.flashcards",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/builtin/review-flashcards/skill.yaml"
        )),
        templates: &[
            (
                "prompts/flashcards.zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-flashcards/prompts/flashcards.zh-CN.md.j2"
                )),
            ),
            (
                "prompts/flashcards.en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/builtin/review-flashcards/prompts/flashcards.en-US.md.j2"
                )),
            ),
        ],
    },
];

pub fn builtin_templates_map(slug: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(asset) = BUILTIN_SKILLS.iter().find(|s| s.slug == slug) {
        for &(name, src) in asset.templates {
            map.insert(name.to_string(), src.to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::db::open_memory;
    use crate::skills::loader::{
        get_skill_bundle, parse_and_validate_skill_yaml, seed_builtin_skills,
        validate_skill_templates,
    };
    use crate::skills::template::{build_jinja_env, render_named_template, split_system_user_messages};

    #[test]
    fn transfer_challenge_skill_manifest_and_bilingual_prompts_load_and_render() {
        let asset = BUILTIN_SKILLS
            .iter()
            .find(|s| s.slug == "ks.practice.transfer-challenge")
            .expect("ks.practice.transfer-challenge must be registered");

        let def = parse_and_validate_skill_yaml(asset.yaml)
            .expect("transfer-challenge skill.yaml must validate");
        assert_eq!(def.id, "ks.practice.transfer-challenge");
        assert_eq!(def.stage, "practice");
        assert_eq!(def.scope, vec!["course", "plan", "material"]);
        assert_eq!(def.output.output_type, "document");
        let llm_step = def
            .steps
            .iter()
            .find(|s| s.id == "generate")
            .expect("generate step must exist");
        assert_eq!(llm_step.role.as_deref(), Some("reasoner"));

        let templates = builtin_templates_map("ks.practice.transfer-challenge");
        validate_skill_templates(&def, &templates).expect("templates must validate");

        let env = build_jinja_env(&templates).expect("jinja env must build");
        let render_ctx = json!({
            "detail_instructions": "Standard depth",
            "masterySummary": [
                {
                    "kpId": "kp_eigen",
                    "title": "Eigenvalues",
                    "masteryPct": 35,
                    "tier": "weak",
                    "openMistakeCount": 2,
                    "summary": "Av = lambda v with v != 0"
                }
            ],
            "openMistakes": [
                {
                    "errorType": "concept_unclear",
                    "stem": "Zero vector as eigenvector?",
                    "errorReason": "Forgot v != 0",
                    "diagnosis": "Must exclude zero vector"
                }
            ],
            "ctx": {
                "output": {
                    "formattedContext": "[chunk:ck_1|p.4] Every eigenvector is nonzero."
                }
            },
            "custom_prompt": "Emphasize SVD and orthogonality"
        });

        for lang in ["zh-CN", "en-US"] {
            let tmpl_name = format!("prompts/generate.{lang}.md.j2");
            let rendered = render_named_template(&env, &tmpl_name, &render_ctx)
                .expect("transfer-challenge prompt must render");
            let msgs = split_system_user_messages(&rendered);
            assert_eq!(msgs.len(), 2, "expected system + user messages for {lang}");
            let sys = &msgs[0].content;
            let usr = &msgs[1].content;
            assert!(!sys.is_empty(), "system prompt missing for {lang}");
            assert!(!usr.is_empty(), "user prompt missing for {lang}");
            assert!(
                sys.contains("Spot the Flaw") || sys.contains("找错挑战"),
                "prompt ({lang}) must include Spot the Flaw challenge instructions"
            );
            assert!(
                [":::question", "stem: |", "answer: |", "explanation: |"]
                    .iter().all(|marker| sys.contains(marker)),
                "prompt ({lang}) must use the native collapsible answer card"
            );
            assert!(usr.contains("Eigenvalues"));
            assert!(!usr.contains("}}"), "unrendered transfer inputs: {usr}");
            assert!(
                sys.contains("不同数据") || sys.contains("different data"),
                "the candidate solution must not solve the original task"
            );
            assert!(usr.contains("Zero vector as eigenvector?"));
            assert!(usr.contains("[chunk:ck_1|p.4]"));
        }

        // Verify seeding & bundle lookup via SQLite
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let bundle = get_skill_bundle(&conn, "ks.practice.transfer-challenge").unwrap();
        assert_eq!(bundle.source, "builtin");
        assert_eq!(bundle.definition.id, "ks.practice.transfer-challenge");
        assert!(bundle.templates.contains_key("prompts/generate.zh-CN.md.j2"));
        assert!(bundle.templates.contains_key("prompts/generate.en-US.md.j2"));
    }

    #[test]
    fn review_study_guide_skill_manifest_and_bilingual_prompts_load_and_render() {
        let asset = BUILTIN_SKILLS
            .iter()
            .find(|s| s.slug == "ks.review.study-guide")
            .expect("ks.review.study-guide must be registered");

        let def = parse_and_validate_skill_yaml(asset.yaml)
            .expect("review-study-guide skill.yaml must validate");
        assert_eq!(def.id, "ks.review.study-guide");
        assert_eq!(def.stage, "review");
        assert_eq!(def.scope, vec!["course", "material", "plan", "section"]);
        assert_eq!(def.output.output_type, "document");
        assert_eq!(def.steps.len(), 4);

        let templates = builtin_templates_map("ks.review.study-guide");
        validate_skill_templates(&def, &templates).expect("templates must validate");

        let env = build_jinja_env(&templates).expect("jinja env must build");
        let unit_ctx = json!({
            "detail_instructions": "Standard depth",
            "item": {
                "materialTitle": "Lecture 1 - Limits.pptx",
                "title": "Epsilon-Delta Definition",
                "pageStart": 1,
                "pageEnd": 18
            },
            "ctx": {
                "output": {
                    "formattedContext": "[chunk:ck_lim|p.3] For every epsilon > 0 there exists delta > 0."
                }
            },
            "draft": {
                "output": "## Lecture 1\nKey limit definition [[cite:ck_lim|p.3]]."
            },
            "custom_prompt": "Highlight exam pitfalls"
        });
        let overview_ctx = json!({
            "detail_instructions": "Standard depth",
            "mapped_count": 3,
            "mapped_text": "### [P1] Ch1\nLimits [[cite:ck_lim|p.3]]",
            "masterySummary": [
                {
                    "title": "Limits",
                    "masteryPct": 42,
                    "tier": "weak",
                    "openMistakeCount": 1,
                    "summary": "Epsilon-delta proof"
                }
            ],
            "openMistakes": [
                {
                    "errorType": "concept_unclear",
                    "stem": "Swap order of quantifiers?",
                    "errorReason": "Quantifier inversion"
                }
            ],
            "custom_prompt": "3-day final review"
        });

        for lang in ["zh-CN", "en-US"] {
            for (prefix, ctx) in [
                ("unit", &unit_ctx),
                ("fact-check", &unit_ctx),
                ("overview", &overview_ctx),
            ] {
                let tmpl_name = format!("prompts/{prefix}.{lang}.md.j2");
                let rendered = render_named_template(&env, &tmpl_name, ctx)
                    .expect("review-study-guide prompt must render");
                let msgs = split_system_user_messages(&rendered);
                assert_eq!(msgs.len(), 2, "expected system+user messages for {tmpl_name}");
                assert!(!msgs[0].content.is_empty());
                assert!(!msgs[1].content.is_empty());
            }
        }

        let mut brief = unit_ctx.clone();
        brief["detail"] = json!("brief");
        brief["detail_instructions"] = json!("Short");
        for (lang, forbidden, required) in [("zh-CN", "定义与直觉", "只用一张表"), ("en-US", "Definition & Intuition", "one table")] {
            let name = format!("prompts/unit.{lang}.md.j2");
            let prompt = render_named_template(&env, &name, &brief).unwrap();
            assert!(!prompt.contains(forbidden), "{lang}");
            assert!(prompt.contains(required) && prompt.contains(":::question"));
        }

        // Verify FinalSkill 5-pillar markers in zh-CN & en-US
        let ov_zh = render_named_template(&env, "prompts/overview.zh-CN.md.j2", &overview_ctx).unwrap();
        assert!(ov_zh.contains("我是如何判断考点的"));
        assert!(ov_zh.contains("暂无明确材料支持"));
        assert!(ov_zh.contains("考试地图"));
        assert!(ov_zh.contains("1/3/7"));

        let ov_en = render_named_template(&env, "prompts/overview.en-US.md.j2", &overview_ctx).unwrap();
        assert!(ov_en.contains("How Exam Points Were Identified"));
        assert!(ov_en.contains("No explicit material support"));
        assert!(ov_en.contains("Exam Map"));
        assert!(ov_en.contains("1/3/7"));

        let unit_zh = render_named_template(&env, "prompts/unit.zh-CN.md.j2", &unit_ctx).unwrap();
        for field in ["考试作用", "定义与直觉", "公式与方法", "典型问法", "易错点", "来源"] {
            assert!(unit_zh.contains(field), "missing zh-CN 6-field marker: {field}");
        }
        for marker in [":::question", "stem: |", "answer: |", "explanation: |", "【评分点】", "【来源模式】", "【常见错误】"] {
            assert!(unit_zh.contains(marker), "missing zh-CN question marker: {marker}");
        }

        let unit_en = render_named_template(&env, "prompts/unit.en-US.md.j2", &unit_ctx).unwrap();
        for field in ["Exam Role", "Definition & Intuition", "Formula & Method", "Typical Prompt", "Common Traps", "Source"] {
            assert!(unit_en.contains(field), "missing en-US 6-field marker: {field}");
        }
        for marker in [":::question", "stem: |", "answer: |", "explanation: |", "[Grading Points]", "[Source Pattern]", "[Common Error]"] {
            assert!(unit_en.contains(marker), "missing en-US question marker: {marker}");
        }

        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let bundle = get_skill_bundle(&conn, "ks.review.study-guide").unwrap();
        assert_eq!(bundle.source, "builtin");
        assert_eq!(bundle.definition.id, "ks.review.study-guide");
        assert_eq!(bundle.templates.len(), 6);
    }

    #[test]
    fn study_documents_include_checks_without_requiring_a_new_schema_for_old_tasks() {
        for lang in ["zh-CN", "en-US"] {
            let env = build_jinja_env(&builtin_templates_map("ks.preview.prereq-check")).unwrap();
            let rendered = render_named_template(&env, &format!("prompts/render.{lang}.md.j2"), &json!({
                "analyze": { "output": { "prerequisites": [
                    {"topic":"Old", "reason":"Review this", "chunk_id":"src0"},
                    {"topic":"New", "status":"untested", "check":"Compute $2+3$\nnow",
                     "answer":"$5$", "chunk_id":"src1", "reason":"Practice sums"}
                ] } }
            })).unwrap();
            assert!(rendered.contains("Review this"));
            assert_eq!(rendered.matches(":::question").count(), 1);
            let card = rendered.split_once(":::question").unwrap().1;
            assert!(card.contains("stem: |\n  Compute $2+3$ now"));
            assert!(card.contains("answer: |\n  $5$"));
            assert!(!rendered.contains("\n\n\n"));
            let env = build_jinja_env(&builtin_templates_map("ks.learn.lecture-notes")).unwrap();
            let prompt = render_named_template(&env, &format!("prompts/lecture.{lang}.md.j2"), &json!({
                "item":{"title":"Vectors"}, "ctx":{"output":{"formattedContext":"[chunk:src1|p.3]"}}
            })).unwrap();
            assert!(prompt.contains(":::question") && prompt.contains("answer: |"));
            assert!(prompt.contains("[chunk:ID|p.N]") && prompt.contains("[[cite:ID|p.N]]"));
            let brief = render_named_template(&env, &format!("prompts/lecture.{lang}.md.j2"), &json!({
                "detail":"brief", "out_lang":lang,
                "item":{"title":"Vectors"}, "ctx":{"output":{"formattedContext":"[chunk:src1|p.3]"}}
            })).unwrap();
            let example = if lang == "zh-CN" { "代表题" } else { "representative example" };
            assert!(prompt.contains(example) && !brief.contains(example));
            assert!(brief.contains(":::question") && brief.contains("answer: |"));
            for pass in ["lecture", "fact-check"] {
                let rendered = render_named_template(&env, &format!("prompts/{pass}.{lang}.md.j2"), &json!({
                    "item":{"materialTitle":"Volume 2","title":"10. Vectors","pageStart":3,"pageEnd":3},
                    "ctx":{"output":{"formattedContext":"[chunk:src1|p.3]"}},
                    "draft":{"output":"Notes"}
                })).unwrap();
                assert!(rendered.contains("\n# 10. Vectors\n"));
                assert!(rendered.contains("Volume 2") && !rendered.contains("3–3"));
            }
        }
    }

    #[test]
    fn shared_partials_and_review_cram_flashcards_render_all_tiers() {
        assert_eq!(SHARED_DETAIL_PARTIALS.len(), 6);
        assert_eq!(SHARED_FORMAT_PARTIALS.len(), 2);

        for slug in ["ks.review.cram-sheet", "ks.review.flashcards"] {
            let asset = BUILTIN_SKILLS
                .iter()
                .find(|s| s.slug == slug)
                .expect("review skill must be registered");
            let def = parse_and_validate_skill_yaml(asset.yaml).expect("yaml must validate");
            assert!(def.params.contains_key("detail"), "{slug} must declare params.detail");
            let templates = builtin_templates_map(slug);
            validate_skill_templates(&def, &templates).expect("templates must validate");
            let env = build_jinja_env(&templates).unwrap();

            for lang in ["zh-CN", "en-US"] {
                for tier in ["brief", "standard", "deep"] {
                    let tmpl_name = if slug == "ks.review.cram-sheet" {
                        format!("prompts/cram.{lang}.md.j2")
                    } else {
                        format!("prompts/flashcards.{lang}.md.j2")
                    };
                    let rendered = render_named_template(
                        &env,
                        &tmpl_name,
                        &json!({
                            "detail": tier,
                            "out_lang": lang,
                            "count": 15,
                            "scope_title": "Linear Algebra",
                            "ctx": { "output": { "formattedContext": "[chunk:c1|p.2] Eigenvalues." } },
                            "custom_prompt": "Focus on symmetric matrices"
                        }),
                    )
                    .unwrap();
                    let msgs = split_system_user_messages(&rendered);
                    assert_eq!(msgs.len(), 2, "expected system+user for {slug} {lang} {tier}");
                    assert!(!msgs[0].content.is_empty());
                    assert!(!msgs[1].content.is_empty());
                }
            }
        }
    }
}
