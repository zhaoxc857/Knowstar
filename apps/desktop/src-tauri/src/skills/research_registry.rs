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
                "prompts/critic-methodology-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-methodology-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/critic-methodology-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-methodology-en-US.md.j2"
                )),
            ),
            (
                "prompts/critic-empirical-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-empirical-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/critic-empirical-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-empirical-en-US.md.j2"
                )),
            ),
            (
                "prompts/critic-clarity-zh-CN.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-clarity-zh-CN.md.j2"
                )),
            ),
            (
                "prompts/critic-clarity-en-US.md.j2",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../skills/research/peer-review/prompts/critic-clarity-en-US.md.j2"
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
