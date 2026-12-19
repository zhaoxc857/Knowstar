use rusqlite::{Connection, params};

use crate::db::now_millis;
use crate::error::AppResult;

pub struct BuiltinInteractiveTemplate {
    pub slug: &'static str,
    pub category: &'static str,
    pub name_zh: &'static str,
    pub name_en: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
    pub html_template: &'static str,
    pub json_schema: &'static str,
}

pub const BUILTIN_TEMPLATES: &[BuiltinInteractiveTemplate] = &[
    BuiltinInteractiveTemplate {
        slug: "flashcards",
        category: "memory",
        name_zh: "交互式闪卡",
        name_en: "Interactive Flashcards",
        desc_zh: "支持翻转、快捷键、自评统计与 KaTeX 公式的记忆闪卡",
        desc_en: "Flippable memory flashcards with keyboard shortcuts, self-rating stats, and KaTeX math",
        html_template: include_str!("../../assets/interactive-templates/flashcards.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/flashcards.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "quiz",
        category: "assessment",
        name_zh: "交互式测验",
        name_en: "Interactive Quiz",
        desc_zh: "支持单选、多选、判断、填空与即时解析和错题汇总",
        desc_en: "Interactive quiz supporting single/multi-choice, true/false, fill-in-the-blank, and instant explanations",
        html_template: include_str!("../../assets/interactive-templates/quiz.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/quiz.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "concept-map",
        category: "diagram",
        name_zh: "概念关系图",
        name_en: "Concept Map",
        desc_zh: "可拖拽节点与连线关系的概念图谱浏览器",
        desc_en: "Draggable SVG concept graph with labeled edges and detail inspection",
        html_template: include_str!("../../assets/interactive-templates/concept-map.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/concept-map.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "timeline",
        category: "timeline",
        name_zh: "交互式时间轴",
        name_en: "Interactive Timeline",
        desc_zh: "支持横纵视图切换、阶段筛选与事件详情展开",
        desc_en: "Timeline with horizontal/vertical toggle, stage filters, and expandable event details",
        html_template: include_str!("../../assets/interactive-templates/timeline.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/timeline.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "step-derivation",
        category: "math",
        name_zh: "分步推导器",
        name_en: "Step-by-Step Derivation",
        desc_zh: "逐步揭示公式推导、规则高亮与提示开关（支持 KaTeX）",
        desc_en: "Progressive step-by-step formula derivation with rule highlights, hints, and KaTeX math",
        html_template: include_str!("../../assets/interactive-templates/step-derivation.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/step-derivation.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "param-explorer",
        category: "simulation",
        name_zh: "参数探索器",
        name_en: "Parameter Explorer",
        desc_zh: "滑块调参、预设方案与实时函数曲线可视化",
        desc_en: "Interactive parameter sliders, presets, and real-time curve visualization",
        html_template: include_str!("../../assets/interactive-templates/param-explorer.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/param-explorer.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "comparison-table",
        category: "comparison",
        name_zh: "对比矩阵表",
        name_en: "Comparison Matrix",
        desc_zh: "多概念多维度对比表，支持搜索过滤与差异高亮",
        desc_en: "Multi-concept comparison table with search filtering and diff highlighting",
        html_template: include_str!("../../assets/interactive-templates/comparison-table.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/comparison-table.schema.json"
        )),
    },
    BuiltinInteractiveTemplate {
        slug: "mindmap",
        category: "diagram",
        name_zh: "交互式思维导图",
        name_en: "Interactive Mindmap",
        desc_zh: "支持缩放、平移与节点折叠/展开的树状思维导图",
        desc_en: "Interactive zoom/pan/collapse tree mindmap visualization",
        html_template: include_str!("../../assets/interactive-templates/mindmap.html"),
        json_schema: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/interactive-templates/schemas/mindmap.schema.json"
        )),
    },
];

pub fn seed_builtin_templates(conn: &Connection) -> AppResult<usize> {
    let now = now_millis();
    let mut count = 0usize;

    for tpl in BUILTIN_TEMPLATES {
        let id = format!("tpl_builtin_{}", tpl.slug);
        let name_json = serde_json::json!({
            "zh-CN": tpl.name_zh,
            "en-US": tpl.name_en,
        })
        .to_string();
        let desc_json = serde_json::json!({
            "zh-CN": tpl.desc_zh,
            "en-US": tpl.desc_en,
        })
        .to_string();

        conn.execute(
            "INSERT INTO interactive_template (
                id, slug, name_json, description_json, category,
                html_template, json_schema, source, created_at, updated_at, deleted_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'builtin', ?8, ?8, NULL)
             ON CONFLICT(slug) DO UPDATE SET
                name_json = excluded.name_json,
                description_json = excluded.description_json,
                category = excluded.category,
                html_template = excluded.html_template,
                json_schema = excluded.json_schema,
                source = 'builtin',
                updated_at = excluded.updated_at,
                deleted_at = NULL
             WHERE interactive_template.name_json != excluded.name_json
                OR interactive_template.description_json != excluded.description_json
                OR interactive_template.category != excluded.category
                OR interactive_template.html_template != excluded.html_template
                OR interactive_template.json_schema != excluded.json_schema
                OR interactive_template.source != 'builtin'
                OR interactive_template.deleted_at IS NOT NULL",
            params![
                id,
                tpl.slug,
                name_json,
                desc_json,
                tpl.category,
                tpl.html_template,
                tpl.json_schema,
                now,
            ],
        )?;
        count += 1;
    }

    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;

    #[test]
    fn seed_builtin_templates_skips_unchanged_rows_and_restores_modified_rows() {
        let conn = open_memory().unwrap();
        assert_eq!(seed_builtin_templates(&conn).unwrap(), 8);

        // Pin updated_at to an older sentinel timestamp
        conn.execute("UPDATE interactive_template SET updated_at = 12345", [])
            .unwrap();

        // Re-seeding identical builtin templates must perform 0 SQLite rewrites
        assert_eq!(seed_builtin_templates(&conn).unwrap(), 8);
        let max_updated: i64 = conn
            .query_row(
                "SELECT MAX(updated_at) FROM interactive_template WHERE source = 'builtin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            max_updated, 12345,
            "unchanged builtin templates should not be rewritten on startup"
        );

        // Soft-deleting or mutating one builtin template must trigger targeted restoration
        conn.execute(
            "UPDATE interactive_template SET deleted_at = 99999, html_template = 'stale' WHERE slug = 'flashcards'",
            [],
        )
        .unwrap();
        assert_eq!(seed_builtin_templates(&conn).unwrap(), 8);

        let (fc_html, fc_deleted, fc_updated): (String, Option<i64>, i64) = conn
            .query_row(
                "SELECT html_template, deleted_at, updated_at FROM interactive_template WHERE slug = 'flashcards'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(fc_html.contains("data-ks-template=\"flashcards\""));
        assert!(fc_deleted.is_none());
        assert!(fc_updated > 12345);

        // Untouched sibling template still preserves its sentinel updated_at
        let quiz_updated: i64 = conn
            .query_row(
                "SELECT updated_at FROM interactive_template WHERE slug = 'quiz'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(quiz_updated, 12345);
    }
}
