use std::collections::HashMap;

pub struct ResearchSkillAsset {
    pub slug: &'static str,
    pub yaml: &'static str,
    pub templates: &'static [(&'static str, &'static str)],
}

pub const RESEARCH_SKILLS: &[ResearchSkillAsset] = &[
    ResearchSkillAsset {
        slug: "ks.research.quick-card",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/quick-card/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/quick-card/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/quick-card/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.three-pass",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/three-pass/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/three-pass/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/three-pass/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.bilingual-digest",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/bilingual-digest/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/bilingual-digest/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/bilingual-digest/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.compare-matrix",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/compare-matrix/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/compare-matrix/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/compare-matrix/prompts/en-US.md.j2"
                )),
            ),
            (
                "prompts/extract-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/compare-matrix/prompts/extract-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/extract-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/compare-matrix/prompts/extract-en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.literature-review",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/literature-review/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/en-US.md.j2"
                )),
            ),
            (
                "prompts/extract-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/extract-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/extract-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/extract-en-US.md.j2"
                )),
            ),
            (
                "prompts/fact-check-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/fact-check-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/fact-check-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/literature-review/prompts/fact-check-en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.peer-review",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/peer-review/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/en-US.md.j2"
                )),
            ),
            (
                "prompts/critic-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/critic-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-en-US.md.j2"
                )),
            ),
            (
                "prompts/meta-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/meta-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/meta-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/meta-en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.repro-checklist",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/repro-checklist/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/repro-checklist/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/repro-checklist/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    ResearchSkillAsset {
        slug: "ks.research.idea-spark",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../skills/research/idea-spark/skill.yaml"
        )),
        templates: &[
            (
                "prompts/zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/idea-spark/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "prompts/en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/idea-spark/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
];

pub fn is_research_slug(slug: &str) -> bool {
    RESEARCH_SKILLS.iter().any(|r| r.slug == slug)
}

pub fn research_templates_map(slug: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(asset) = RESEARCH_SKILLS.iter().find(|s| s.slug == slug) {
        for &(name, src) in asset.templates {
            map.insert(name.to_string(), src.to_string());
        }
    }
    map
}

#[cfg(test)]
mod contract_tests {
    use std::collections::HashSet;

    use serde_json::json;

    use super::*;
    use crate::llm::ChatRole;
    use crate::skills::loader::{parse_and_validate_skill_yaml, validate_skill_templates};
    use crate::skills::registry::{
        BUILTIN_SKILLS, SHARED_DETAIL_PARTIALS, SHARED_FORMAT_PARTIALS, builtin_templates_map,
    };
    use crate::skills::template::{
        build_jinja_env, prepare_template_context, render_named_template,
        render_split_template_source, resolve_detail_instructions, resolve_format_instructions,
        split_system_user_messages,
    };

    const EXPECTED_BUILTIN_SLUGS: &[&str] = &[
        "ks.learn.extract-kp",
        "ks.learn.lecture-notes",
        "ks.preview.guide",
        "ks.preview.prereq-check",
        "ks.preview.diagnostic-quiz",
        "ks.practice.generate",
        "ks.practice.transfer-challenge",
        "ks.practice.parse-exam",
        "ks.practice.grade-subjective",
        "ks.mistakes.classify",
        "ks.mistakes.variant",
        "ks.review.cram-sheet",
        "ks.review.study-guide",
        "ks.review.flashcards",
    ];

    const EXPECTED_RESEARCH_SLUGS: &[&str] = &[
        "ks.research.quick-card",
        "ks.research.three-pass",
        "ks.research.bilingual-digest",
        "ks.research.compare-matrix",
        "ks.research.literature-review",
        "ks.research.peer-review",
        "ks.research.repro-checklist",
        "ks.research.idea-spark",
    ];

    const NON_DETAIL_SKILLS: &[&str] = &[
        "ks.preview.diagnostic-quiz",
        "ks.practice.parse-exam",
        "ks.practice.grade-subjective",
        "ks.mistakes.classify",
        "ks.learn.extract-kp",
    ];

    fn representative_render_context(detail: &str, out_lang: &str) -> serde_json::Value {
        let difficulty = match detail {
            "brief" | "basic" => "basic",
            "deep" | "challenge" => "challenge",
            _ => "intermediate",
        };
        let mut root = json!({
            "detail": detail,
            "difficulty": difficulty,
            "out_lang": out_lang,
            "count": 6,
            "scope_title": "Convex Optimization & Attention Kernels",
            "citation_style": "apa",
            "citationStyle": "apa",
            "batches_json": "[{\"title\":\"Lagrange Multipliers\",\"summary\":\"First-order KKT stationarity.\"}]",
            "mapped_count": 3,
            "mapped_text": "### [Unit 1] Lagrange Multipliers\nKKT conditions [[cite:ck_1|p.4]].",
            "prereqSummary": "2 of 4 prerequisites mastered; linear independence needs review.",
            "paperIndex": 1,
            "paperCount": 2
        });

        let part_scalars = json!({
            "paperCitationLabel": "Vaswani et al., 2017",
            "paperContext": "Title: Attention Is All You Need (2017)\nAuthors: Vaswani et al.",
            "papersContext": "[1] Vaswani et al. (2017) — Transformer\n[2] Dao (2024) — FlashAttention-3",
            "source_context": "[chunk:ck_1|p.4] Every stationary point satisfies grad L = 0.",
            "user_answer": "Set gradient of f(x) + lambda g(x) to zero.",
            "appeal_reason": "Equivalent vector notation was used.",
            "original_score": 0.6,
            "original_feedback": "Missing constraint equation g(x)=0.",
            "subjectProfileLabel": "Mathematics & Optimization",
            "subjectAutoDetected": true,
            "subjectGuidance": "Emphasize preconditions and exact notation.",
            "questionTypes": ["single_choice", "short_answer"],
            "kpIds": ["kp_1"],
            "custom_prompt": "Keep examples focused on exam-style derivations."
        });

        let part_steps = json!({
            "paper": {
                "id": "paper_1",
                "title": "Attention Is All You Need",
                "year": 2017
            },
            "typeAllocation": [
                { "label": "Single Choice", "kind": "single_choice", "count": 4, "weightPct": 60 },
                { "label": "Short Answer", "kind": "short_answer", "count": 2, "weightPct": 40 }
            ],
            "focusWeights": [
                { "label": "Weak Knowledge Points", "weightPct": 70 },
                { "label": "Core Definitions", "weightPct": 30 }
            ],
            "item": {
                "materialTitle": "Lecture 04 - Constrained Optimization.pdf",
                "title": "Lagrange Multipliers & KKT",
                "pageStart": 1,
                "pageEnd": 18
            },
            "ctx": {
                "output": {
                    "formattedContext": "[chunk:ck_1|p.4] Necessary optimality condition requires $\\nabla f(x^*) + \\lambda \\nabla g(x^*) = 0$ and $g(x^*) = 0$."
                }
            },
            "draft": {
                "output": "## Lagrange Multipliers\nCore formula $\\mathcal{L}(x,\\lambda)=f(x)+\\lambda g(x)$ [[cite:ck_1|p.4]]."
            },
            "review": {
                "output": "## 1. Scope\nTransformer survey [Vaswani et al., 2017] [[cite:ck_1|p.4]].\n\n## References\n[1] Vaswani et al. (2017)."
            },
            "extract_papers": {
                "text": "### [Vaswani et al., 2017]\n- Method: Scaled dot-product attention [[cite:ck_1|p.4]]."
            },
            "panel": {
                "output": {
                    "methodology_critic": "- **[Major]** Missing regularity check [[cite:ck_1|p.4]].",
                    "empirical_critic": "- **[Minor]** Missing variance across seeds [[cite:ck_1|p.4]].",
                    "clarity_critic": "- **[Minor]** Symbol table incomplete [[cite:ck_1|p.4]]."
                }
            }
        });

        let part_learning = json!({
            "analyze": {
                "output": {
                    "summary": "Core calculus is solid; review constraint qualification before class.",
                    "prerequisites": [
                        {
                            "topic": "Gradient & Jacobian",
                            "status": "mastered",
                            "reason": "Required for first-order stationary equations.",
                            "chunk_id": "ck_1"
                        },
                        {
                            "topic": "Linear Independence (LICQ)",
                            "status": "needs_review",
                            "reason": "Prevents degenerate Lagrange multipliers; review rank test.",
                            "chunk_id": "ck_1"
                        }
                    ]
                }
            },
            "question": {
                "kind": "short_answer",
                "stem": "State the first-order necessary conditions for min f(x) s.t. g(x)=0.",
                "answer_key": "grad_x L(x, lambda) = 0 and g(x) = 0 under LICQ.",
                "rubric": "(1) Lagrangian (40%); (2) stationarity + feasibility (40%); (3) regularity (20%)."
            },
            "mistake": {
                "id": "mst_1",
                "stem": "Find extrema of f(x,y) subject to g(x,y)=0.",
                "errorType": "concept_unclear",
                "errorReason": "Omitted g(x,y)=0 feasibility equation",
                "diagnosis": "Must solve stationarity jointly with g(x,y)=0.",
                "kpId": "kp_1",
                "kpTitle": "Lagrange Multipliers",
                "userAnswer": "grad f = 0",
                "answerKey": "grad f + lambda grad g = 0 and g = 0",
                "explanation": "Couple gradient equation with constraint.",
                "notes": "Forgot constraint equation."
            },
            "knowledgePoints": [
                {
                    "id": "kp_1",
                    "kpId": "kp_1",
                    "title": "Lagrange Multipliers",
                    "summary": "Converts equality-constrained extrema into stationary conditions of L(x,lambda).",
                    "prereqTitles": ["Partial Derivatives", "Implicit Function Theorem"]
                }
            ],
            "masterySummary": [
                {
                    "id": "kp_1",
                    "kpId": "kp_1",
                    "title": "Lagrange Multipliers",
                    "masteryPct": 38,
                    "tier": "weak",
                    "openMistakeCount": 2,
                    "summary": "First-order constrained optimality."
                }
            ],
            "openMistakes": [
                {
                    "id": "mst_1",
                    "errorType": "concept_unclear",
                    "kpTitle": "Lagrange Multipliers",
                    "stem": "Swap quantifier or drop g(x)=0?",
                    "errorReason": "Omitted constraint equation",
                    "diagnosis": "Solve stationarity together with g(x)=0."
                }
            ]
        });

        let root_map = root.as_object_mut().unwrap();
        root_map.extend(part_scalars.as_object().unwrap().clone());
        root_map.extend(part_steps.as_object().unwrap().clone());
        root_map.extend(part_learning.as_object().unwrap().clone());
        root
    }

    fn infer_template_lang(template_name: &str) -> &'static str {
        if template_name.contains("zh-CN") {
            "zh-CN"
        } else {
            "en-US"
        }
    }

    fn primary_document_prompt_template(skill_id: &str, lang: &str) -> String {
        match skill_id {
            "ks.learn.lecture-notes" => format!("prompts/lecture.{lang}.md.j2"),
            "ks.preview.guide" => format!("prompts/guide.{lang}.md.j2"),
            "ks.preview.prereq-check" => format!("prompts/analyze.{lang}.md.j2"),
            "ks.practice.transfer-challenge" => format!("prompts/generate.{lang}.md.j2"),
            "ks.review.cram-sheet" => format!("prompts/cram.{lang}.md.j2"),
            "ks.review.study-guide" => format!("prompts/unit.{lang}.md.j2"),
            slug if slug.starts_with("ks.research.") => format!("prompts/{lang}.md.j2"),
            other => panic!("Unexpected document skill id: {other}"),
        }
    }

    fn assert_no_positive_backslash_math_delimiters(label: &str, text: &str) {
        const ALLOWED_PROHIBITION_OR_REPAIR_MARKERS: &[&str] = &[
            "never",
            "do not",
            "don't",
            "forbid",
            "forbidden",
            "ban",
            "avoid",
            "not `\\(",
            "not \\(",
            "convert",
            "replace",
            "fix",
            "严禁",
            "禁止",
            "不要",
            "不得",
            "不可",
            "切勿",
            "改为",
            "替换",
            "修复",
        ];

        for (line_idx, line) in text.lines().enumerate() {
            if line.contains("\\(") || line.contains("\\[") {
                let lower = line.to_ascii_lowercase();
                let is_prohibition_or_repair = ALLOWED_PROHIBITION_OR_REPAIR_MARKERS
                    .iter()
                    .any(|marker| lower.contains(marker) || line.contains(marker));
                assert!(
                    is_prohibition_or_repair,
                    "Template '{label}' line {} contains positive/unescaped \\( or \\[ math delimiter: {line}",
                    line_idx + 1
                );
            }
        }
    }

    #[test]
    fn all_22_builtin_and_research_skills_validate_yaml_and_template_maps() {
        assert_eq!(BUILTIN_SKILLS.len(), 14, "expected 14 builtin skills");
        assert_eq!(RESEARCH_SKILLS.len(), 8, "expected 8 research skills");

        let mut seen_slugs = HashSet::new();
        let mut total_templates = 0usize;
        let mut detail_enabled_count = 0usize;

        for asset in BUILTIN_SKILLS {
            assert!(
                EXPECTED_BUILTIN_SLUGS.contains(&asset.slug),
                "unexpected builtin slug '{}'",
                asset.slug
            );
            assert!(!is_research_slug(asset.slug));
            assert!(
                seen_slugs.insert(asset.slug),
                "duplicate builtin slug '{}'",
                asset.slug
            );

            let def = parse_and_validate_skill_yaml(asset.yaml)
                .unwrap_or_else(|e| panic!("builtin '{}' skill.yaml invalid: {e}", asset.slug));
            assert_eq!(def.id, asset.slug);
            assert!(!def.name["zh-CN"].trim().is_empty());
            assert!(!def.name["en-US"].trim().is_empty());
            assert!(!def.description["zh-CN"].trim().is_empty());
            assert!(!def.description["en-US"].trim().is_empty());

            let templates = builtin_templates_map(asset.slug);
            assert_eq!(templates.len(), asset.templates.len());
            total_templates += templates.len();
            validate_skill_templates(&def, &templates)
                .unwrap_or_else(|e| panic!("builtin '{}' templates invalid: {e}", asset.slug));

            if def.params.contains_key("detail") {
                detail_enabled_count += 1;
                assert!(
                    !NON_DETAIL_SKILLS.contains(&asset.slug),
                    "non-detail skill '{}' should not require detail",
                    asset.slug
                );
            } else {
                assert!(
                    NON_DETAIL_SKILLS.contains(&asset.slug),
                    "skill '{}' is missing expected params.detail",
                    asset.slug
                );
            }

            if asset.slug == "ks.learn.extract-kp" {
                let batch_step = def
                    .steps
                    .iter()
                    .find(|s| s.with.get("max_batch_tokens").is_some())
                    .expect("ks.learn.extract-kp must retain max_batch_tokens step");
                assert_eq!(
                    batch_step.with.get("max_batch_tokens"),
                    Some(&json!(4500)),
                    "ks.learn.extract-kp max_batch_tokens must remain locked at 4500"
                );
            }
        }

        for asset in RESEARCH_SKILLS {
            assert!(
                EXPECTED_RESEARCH_SLUGS.contains(&asset.slug),
                "unexpected research slug '{}'",
                asset.slug
            );
            assert!(is_research_slug(asset.slug));
            assert!(
                seen_slugs.insert(asset.slug),
                "duplicate research slug '{}'",
                asset.slug
            );

            let def = parse_and_validate_skill_yaml(asset.yaml)
                .unwrap_or_else(|e| panic!("research '{}' skill.yaml invalid: {e}", asset.slug));
            assert_eq!(def.id, asset.slug);
            assert_eq!(def.stage, "research");
            assert_eq!(def.output.output_type, "document");
            assert!(!def.name["zh-CN"].trim().is_empty());
            assert!(!def.name["en-US"].trim().is_empty());
            assert!(!def.description["zh-CN"].trim().is_empty());
            assert!(!def.description["en-US"].trim().is_empty());

            let templates = research_templates_map(asset.slug);
            assert_eq!(templates.len(), asset.templates.len());
            total_templates += templates.len();
            validate_skill_templates(&def, &templates)
                .unwrap_or_else(|e| panic!("research '{}' templates invalid: {e}", asset.slug));

            if def.params.contains_key("detail") {
                detail_enabled_count += 1;
            }
        }

        assert_eq!(seen_slugs.len(), 22, "expected 22 unique skills");
        assert_eq!(total_templates, 64, "expected 64 total .j2 templates across 22 skills");
        assert_eq!(
            detail_enabled_count, 17,
            "expected 17 / 22 skills (14 document + flashcards, practice-generate, mistakes-variant) to declare params.detail"
        );
    }

    #[test]
    fn shared_detail_and_format_partials_enforce_r1_caps_locked_markers_and_auto_append() {
        assert_eq!(SHARED_DETAIL_PARTIALS.len(), 6);
        assert_eq!(SHARED_FORMAT_PARTIALS.len(), 2);

        let detail_map: HashMap<&str, &str> = SHARED_DETAIL_PARTIALS.iter().copied().collect();
        let format_map: HashMap<&str, &str> = SHARED_FORMAT_PARTIALS.iter().copied().collect();

        // zh-CN R1 caps & locked tier headers
        let brief_zh = detail_map["_shared/detail/brief.zh-CN.md"];
        assert!(brief_zh.contains("详细程度：速览（Brief）"));
        assert!(brief_zh.contains("150") && brief_zh.contains("300"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/brief.zh-CN.md", brief_zh);

        let std_zh = detail_map["_shared/detail/standard.zh-CN.md"];
        assert!(std_zh.contains("详细程度：标准（Standard）"));
        assert!(std_zh.contains("350") && std_zh.contains("650"));
        assert!(!std_zh.contains("1200") && !std_zh.contains("2000"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/standard.zh-CN.md", std_zh);

        let deep_zh = detail_map["_shared/detail/deep.zh-CN.md"];
        assert!(deep_zh.contains("详细程度：精讲（Deep）"));
        assert!(deep_zh.contains("900") && deep_zh.contains("1400"));
        assert!(!deep_zh.contains("2500") && !deep_zh.contains("4000"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/deep.zh-CN.md", deep_zh);

        // en-US R1 caps & locked "Detail Tier: Brief|Standard|Deep" markers
        let brief_en = detail_map["_shared/detail/brief.en-US.md"];
        assert!(brief_en.contains("Detail Tier: Brief"));
        assert!(brief_en.contains("120") && brief_en.contains("220"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/brief.en-US.md", brief_en);

        let std_en = detail_map["_shared/detail/standard.en-US.md"];
        assert!(std_en.contains("Detail Tier: Standard"));
        assert!(std_en.contains("250") && std_en.contains("450"));
        assert!(!std_en.contains("700–1200") && !std_en.contains("1200"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/standard.en-US.md", std_en);

        let deep_en = detail_map["_shared/detail/deep.en-US.md"];
        assert!(deep_en.contains("Detail Tier: Deep"));
        assert!(
            deep_en.contains("650") && (deep_en.contains("1,000") || deep_en.contains("1000"))
        );
        assert!(!deep_en.contains("2500"));
        assert_no_positive_backslash_math_delimiters("_shared/detail/deep.en-US.md", deep_en);

        // _shared/format/ks-doc.{zh-CN,en-US}.md partials
        let fmt_zh = format_map["_shared/format/ks-doc.zh-CN.md"];
        assert!(fmt_zh.contains("$...$") && fmt_zh.contains("$$...$$"));
        assert!(fmt_zh.contains("[[cite:"));
        assert!(fmt_zh.contains("暂无明确材料支持"));
        assert_no_positive_backslash_math_delimiters("_shared/format/ks-doc.zh-CN.md", fmt_zh);

        let fmt_en = format_map["_shared/format/ks-doc.en-US.md"];
        assert!(fmt_en.contains("$...$") && fmt_en.contains("$$...$$"));
        assert!(fmt_en.contains("[[cite:"));
        assert!(fmt_en.contains("No explicit material support"));
        assert_no_positive_backslash_math_delimiters("_shared/format/ks-doc.en-US.md", fmt_en);

        // Auto-appending in prepare_template_context across all tiers and languages
        for lang in ["zh-CN", "en-US"] {
            let expected_fmt = resolve_format_instructions(lang);
            assert!(!expected_fmt.is_empty());
            for tier in ["brief", "standard", "deep"] {
                let expected_detail = resolve_detail_instructions(tier, lang);
                assert!(!expected_detail.is_empty());

                let prepared = prepare_template_context(&json!({
                    "detail": tier,
                    "out_lang": lang
                }));
                let combined = prepared["detail_instructions"]
                    .as_str()
                    .expect("detail_instructions must be auto-injected");
                assert!(
                    combined.contains(expected_detail),
                    "detail_instructions missing detail partial for {tier}.{lang}"
                );
                assert!(
                    combined.contains(expected_fmt),
                    "detail_instructions missing auto-appended format partial for {tier}.{lang}"
                );
                assert!(
                    prepared.get("format_instructions").is_none(),
                    "unused standalone format_instructions key should not be injected"
                );
            }
        }

        // Caller-supplied custom detail_instructions override remains untouched
        let custom_override = prepare_template_context(&json!({
            "detail_instructions": "Unit-test custom override"
        }));
        assert_eq!(
            custom_override["detail_instructions"].as_str(),
            Some("Unit-test custom override")
        );
    }

    #[test]
    fn all_14_document_skills_declare_detail_standard_and_render_distinct_tiers_bilingually() {
        let mut doc_skills: Vec<(&str, &str, HashMap<String, String>)> = Vec::new();

        for asset in BUILTIN_SKILLS {
            let def = parse_and_validate_skill_yaml(asset.yaml).unwrap();
            if def.output.output_type == "document" {
                doc_skills.push((asset.slug, asset.yaml, builtin_templates_map(asset.slug)));
            }
        }
        for asset in RESEARCH_SKILLS {
            let def = parse_and_validate_skill_yaml(asset.yaml).unwrap();
            if def.output.output_type == "document" {
                doc_skills.push((asset.slug, asset.yaml, research_templates_map(asset.slug)));
            }
        }

        assert_eq!(
            doc_skills.len(),
            14,
            "expected 14 Document skills (6 builtin + 8 research)"
        );

        for (slug, yaml, templates) in &doc_skills {
            let def = parse_and_validate_skill_yaml(yaml).unwrap();
            let detail_param = def
                .params
                .get("detail")
                .unwrap_or_else(|| panic!("Document skill '{slug}' must declare params.detail"));
            assert_eq!(detail_param.param_type, "enum", "{slug} detail must be enum");
            for tier in ["brief", "standard", "deep"] {
                assert!(
                    detail_param.values.iter().any(|v| v == tier),
                    "{slug} params.detail missing tier '{tier}'"
                );
            }
            assert_eq!(
                detail_param.default,
                Some(json!("standard")),
                "{slug} params.detail default must equal 'standard'"
            );

            let env = build_jinja_env(templates).unwrap();
            for lang in ["zh-CN", "en-US"] {
                let tmpl_name = primary_document_prompt_template(slug, lang);
                let mut rendered_by_tier = Vec::with_capacity(3);

                for tier in ["brief", "standard", "deep"] {
                    let ctx = representative_render_context(tier, lang);
                    let rendered = render_named_template(&env, &tmpl_name, &ctx)
                        .unwrap_or_else(|e| {
                            panic!("failed rendering {slug} {tmpl_name} ({tier}): {e}")
                        });
                    let msgs = split_system_user_messages(&rendered);
                    assert_eq!(
                        msgs.len(),
                        2,
                        "Document skill '{slug}' ({tmpl_name}, {tier}) must split into System + User"
                    );
                    assert_eq!(msgs[0].role, ChatRole::System);
                    assert_eq!(msgs[1].role, ChatRole::User);
                    assert!(!msgs[0].content.is_empty());
                    assert!(!msgs[1].content.is_empty());

                    let raw_src = templates
                        .get(&tmpl_name)
                        .expect("primary template must exist in skill map");
                    let pre_split = render_split_template_source(&env, raw_src, &ctx).unwrap();
                    assert_eq!(pre_split.len(), 2);
                    assert_eq!(pre_split[0].role, ChatRole::System);
                    assert_eq!(pre_split[1].role, ChatRole::User);

                    rendered_by_tier.push(rendered);
                }

                assert_ne!(
                    rendered_by_tier[0], rendered_by_tier[1],
                    "{slug} ({lang}) brief vs standard rendered prompts must differ"
                );
                assert_ne!(
                    rendered_by_tier[1], rendered_by_tier[2],
                    "{slug} ({lang}) standard vs deep rendered prompts must differ"
                );
                assert_ne!(
                    rendered_by_tier[0], rendered_by_tier[2],
                    "{slug} ({lang}) brief vs deep rendered prompts must differ"
                );
            }
        }
    }

    #[test]
    fn review_study_guide_finalskill_5_pillars_and_cram_flashcards_detail_contracts() {
        // 1. ks.review.study-guide FinalSkill 5 pillars (zh-CN & en-US)
        let sg_templates = builtin_templates_map("ks.review.study-guide");
        let sg_env = build_jinja_env(&sg_templates).unwrap();

        let ov_zh = render_named_template(
            &sg_env,
            "prompts/overview.zh-CN.md.j2",
            &representative_render_context("standard", "zh-CN"),
        )
        .unwrap();
        let ov_zh_msgs = split_system_user_messages(&ov_zh);
        assert_eq!(ov_zh_msgs.len(), 2);
        assert!(
            ov_zh.contains("我是如何判断考点的"),
            "study-guide overview.zh-CN missing Pillar 1 '我是如何判断考点的'"
        );
        assert!(
            ov_zh.contains("暂无明确材料支持"),
            "study-guide overview.zh-CN missing anti-fabrication literal '暂无明确材料支持'"
        );
        assert!(
            ov_zh.contains("考试地图"),
            "study-guide overview.zh-CN missing Pillar 2 '考试地图'"
        );
        assert!(
            ov_zh.contains("速查") && (ov_zh.contains("1") && ov_zh.contains("3") && ov_zh.contains("7")),
            "study-guide overview.zh-CN missing Pillar 4 Cheat Sheet & 1/3/7-Day Sprint Path"
        );

        let ov_en = render_named_template(
            &sg_env,
            "prompts/overview.en-US.md.j2",
            &representative_render_context("standard", "en-US"),
        )
        .unwrap();
        let ov_en_msgs = split_system_user_messages(&ov_en);
        assert_eq!(ov_en_msgs.len(), 2);
        assert!(
            ov_en.contains("How Exam Points Were Identified"),
            "study-guide overview.en-US missing Pillar 1 'How Exam Points Were Identified'"
        );
        assert!(
            ov_en.contains("No explicit material support"),
            "study-guide overview.en-US missing anti-fabrication literal 'No explicit material support'"
        );
        assert!(
            ov_en.contains("Exam Map"),
            "study-guide overview.en-US missing Pillar 2 'Exam Map'"
        );
        assert!(
            ov_en.contains("Cheat Sheet"),
            "study-guide overview.en-US missing Pillar 4 'Cheat Sheet'"
        );

        // Verify overview also differentiates brief / standard / deep
        for lang in ["zh-CN", "en-US"] {
            let tmpl = format!("prompts/overview.{lang}.md.j2");
            let b = render_named_template(&sg_env, &tmpl, &representative_render_context("brief", lang)).unwrap();
            let s = render_named_template(&sg_env, &tmpl, &representative_render_context("standard", lang)).unwrap();
            let d = render_named_template(&sg_env, &tmpl, &representative_render_context("deep", lang)).unwrap();
            assert_ne!(b, s);
            assert_ne!(s, d);
        }

        // Pillar 3 (6 card fields) & Pillar 5 (:::question with YAML | literal block scalars)
        let unit_zh = render_named_template(
            &sg_env,
            "prompts/unit.zh-CN.md.j2",
            &representative_render_context("standard", "zh-CN"),
        )
        .unwrap();
        for field in [
            "考试作用",
            "定义与直觉",
            "公式与方法",
            "典型问法",
            "易错点",
            "来源",
        ] {
            assert!(
                unit_zh.contains(field),
                "study-guide unit.zh-CN missing FinalSkill 6-field marker '{field}'"
            );
        }
        for yaml_block_marker in [":::question", "stem: |", "answer: |", "explanation: |"] {
            assert!(
                unit_zh.contains(yaml_block_marker),
                "study-guide unit.zh-CN missing export-safe YAML block marker '{yaml_block_marker}'"
            );
        }

        let unit_en = render_named_template(
            &sg_env,
            "prompts/unit.en-US.md.j2",
            &representative_render_context("standard", "en-US"),
        )
        .unwrap();
        for field in [
            "Exam Role",
            "Definition & Intuition",
            "Formula & Method",
            "Typical Prompt",
            "Common Traps",
            "Source",
        ] {
            assert!(
                unit_en.contains(field),
                "study-guide unit.en-US missing FinalSkill 6-field marker '{field}'"
            );
        }
        for yaml_block_marker in [":::question", "stem: |", "answer: |", "explanation: |"] {
            assert!(
                unit_en.contains(yaml_block_marker),
                "study-guide unit.en-US missing export-safe YAML block marker '{yaml_block_marker}'"
            );
        }

        // 2. ks.review.cram-sheet & ks.review.flashcards detail wiring
        let cram_templates = builtin_templates_map("ks.review.cram-sheet");
        let cram_env = build_jinja_env(&cram_templates).unwrap();
        for (lang, no_support_marker) in [
            ("zh-CN", "暂无明确材料支持"),
            ("en-US", "No explicit material support"),
        ] {
            let tmpl = format!("prompts/cram.{lang}.md.j2");
            let rendered_std = render_named_template(
                &cram_env,
                &tmpl,
                &representative_render_context("standard", lang),
            )
            .unwrap();
            assert!(
                rendered_std.contains(no_support_marker),
                "cram-sheet ({lang}) must enforce anti-fabrication marker '{no_support_marker}'"
            );
        }

        let fc_asset = BUILTIN_SKILLS
            .iter()
            .find(|s| s.slug == "ks.review.flashcards")
            .unwrap();
        let fc_def = parse_and_validate_skill_yaml(fc_asset.yaml).unwrap();
        assert_eq!(
            fc_def.params["detail"].default,
            Some(json!("standard")),
            "ks.review.flashcards params.detail must default to 'standard'"
        );
        let fc_templates = builtin_templates_map("ks.review.flashcards");
        let fc_env = build_jinja_env(&fc_templates).unwrap();
        for lang in ["zh-CN", "en-US"] {
            let tmpl = format!("prompts/flashcards.{lang}.md.j2");
            let b = render_named_template(
                &fc_env,
                &tmpl,
                &representative_render_context("brief", lang),
            )
            .unwrap();
            let s = render_named_template(
                &fc_env,
                &tmpl,
                &representative_render_context("standard", lang),
            )
            .unwrap();
            let d = render_named_template(
                &fc_env,
                &tmpl,
                &representative_render_context("deep", lang),
            )
            .unwrap();
            assert_eq!(split_system_user_messages(&s).len(), 2);
            assert_ne!(
                b, s,
                "ks.review.flashcards ({lang}) must differentiate brief vs standard"
            );
            assert_ne!(
                s, d,
                "ks.review.flashcards ({lang}) must differentiate standard vs deep"
            );
            assert_ne!(
                b, d,
                "ks.review.flashcards ({lang}) must differentiate brief vs deep"
            );
        }
    }

    #[test]
    fn all_64_templates_compile_render_cleanly_and_forbid_positive_backslash_math_delimiters() {
        type SkillTemplatesEntry = (
            &'static str,
            &'static [(&'static str, &'static str)],
            HashMap<String, String>,
        );
        let mut rendered_count = 0usize;

        let all_skill_maps: Vec<SkillTemplatesEntry> = BUILTIN_SKILLS
            .iter()
            .map(|a| (a.slug, a.templates, builtin_templates_map(a.slug)))
            .chain(
                RESEARCH_SKILLS
                    .iter()
                    .map(|a| (a.slug, a.templates, research_templates_map(a.slug))),
            )
            .collect();

        for (slug, raw_slice, templates_map) in &all_skill_maps {
            let env = build_jinja_env(templates_map)
                .unwrap_or_else(|e| panic!("failed building Jinja env for '{slug}': {e}"));

            for &(tmpl_name, tmpl_src) in *raw_slice {
                let label = format!("{slug}::{tmpl_name}");
                assert_no_positive_backslash_math_delimiters(&label, tmpl_src);

                let lang = infer_template_lang(tmpl_name);
                let is_prereq_render_step =
                    *slug == "ks.preview.prereq-check" && tmpl_name.starts_with("prompts/render.");

                for tier in ["brief", "standard", "deep"] {
                    let ctx = representative_render_context(tier, lang);
                    let rendered = render_named_template(&env, tmpl_name, &ctx)
                        .unwrap_or_else(|e| panic!("failed rendering {label} ({tier}): {e}"));
                    assert!(
                        !rendered.trim().is_empty(),
                        "rendered output for {label} ({tier}) must not be empty"
                    );
                    assert_no_positive_backslash_math_delimiters(&label, &rendered);

                    if is_prereq_render_step {
                        assert!(
                            rendered.contains("Gradient & Jacobian")
                                && rendered.contains("[[cite:ck_1"),
                            "prereq-check render report ({lang}) must render topics and citations"
                        );
                    } else {
                        let msgs = split_system_user_messages(&rendered);
                        assert_eq!(
                            msgs.len(),
                            2,
                            "LLM prompt template {label} ({tier}) must split into System + User"
                        );
                        assert_eq!(msgs[0].role, ChatRole::System);
                        assert_eq!(msgs[1].role, ChatRole::User);
                        assert!(!msgs[0].content.is_empty());
                        assert!(!msgs[1].content.is_empty());
                    }
                }

                // Exercise batch/fallback branches on multi-branch templates
                if *slug == "ks.mistakes.classify" || *slug == "ks.mistakes.variant" {
                    let mut batch_ctx = representative_render_context("standard", lang);
                    batch_ctx.as_object_mut().unwrap().remove("mistake");
                    let batch_rendered = render_named_template(&env, tmpl_name, &batch_ctx)
                        .unwrap_or_else(|e| panic!("failed batch branch for {label}: {e}"));
                    assert_eq!(split_system_user_messages(&batch_rendered).len(), 2);
                }

                if (*slug == "ks.research.compare-matrix"
                    || *slug == "ks.research.literature-review")
                    && (tmpl_name == "prompts/zh-CN.md.j2" || tmpl_name == "prompts/en-US.md.j2")
                {
                    let mut direct_ctx = representative_render_context("standard", lang);
                    direct_ctx.as_object_mut().unwrap().remove("mapped_text");
                    let direct_rendered = render_named_template(&env, tmpl_name, &direct_ctx)
                        .unwrap_or_else(|e| panic!("failed formattedContext fallback for {label}: {e}"));
                    let msgs = split_system_user_messages(&direct_rendered);
                    assert_eq!(msgs.len(), 2);
                    assert!(
                        msgs[1].content.contains("[chunk:ck_1|p.4]"),
                        "{label} must preserve ctx.output.formattedContext fallback when mapped_text is absent"
                    );
                }

                if *slug == "ks.research.peer-review"
                    && (tmpl_name == "prompts/critic-zh-CN.md.j2"
                        || tmpl_name == "prompts/critic-en-US.md.j2")
                {
                    let mut role_outputs = Vec::new();
                    for (role, marker) in [
                        ("methodology", "Methodology & Theory Critic"),
                        ("empirical", "Empirical Rigor & Baselines Critic"),
                        ("clarity", "Clarity & Positioning Critic"),
                    ] {
                        let mut role_ctx = representative_render_context("deep", lang);
                        role_ctx
                            .as_object_mut()
                            .unwrap()
                            .insert("critic_role".to_string(), json!(role));
                        let role_rendered = render_named_template(&env, tmpl_name, &role_ctx)
                            .unwrap_or_else(|e| {
                                panic!("failed rendering {label} for critic_role={role}: {e}")
                            });
                        let msgs = split_system_user_messages(&role_rendered);
                        assert_eq!(msgs.len(), 2);
                        assert!(
                            msgs[0].content.contains(marker),
                            "{label} ({role}) must contain '{marker}'"
                        );
                        role_outputs.push(role_rendered);
                    }
                    assert_ne!(role_outputs[0], role_outputs[1]);
                    assert_ne!(role_outputs[1], role_outputs[2]);
                    assert_ne!(role_outputs[0], role_outputs[2]);
                }

                rendered_count += 1;
            }
        }

        assert_eq!(
            rendered_count, 64,
            "expected all 64 .j2 templates across 22 skills to compile and render"
        );
    }
}
