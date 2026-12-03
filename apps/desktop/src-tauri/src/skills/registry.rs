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
