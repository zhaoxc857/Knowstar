use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::learning::mastery::build_mastery_summary_sorted;
use crate::learning::mistakes::{MistakeListFilter, mistakes_list};
use crate::settings;
use crate::skills::executor::resolve_scope_context_with_options;
use crate::skills::loader::{SkillView, skill_list};
use crate::skills::template::resolve_out_lang;

const MAX_AUTO_SELECTED_ADDONS: usize = 2;
const MAX_ADDON_CANDIDATES: usize = 6;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSkillRecommendRequest {
    pub scope_kind: String,
    pub scope_id: String,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub goal_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedSkillItem {
    pub skill_id: String,
    pub name: String,
    pub source: String,
    pub enabled: bool,
    pub auto_selected: bool,
    pub reason: String,
    pub score: i32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewScopeStats {
    pub material_count: usize,
    pub total_pages: i64,
    pub section_count: usize,
    pub kinds: Vec<String>,
    pub has_formulas: bool,
    pub weak_kp_count: usize,
    pub open_mistake_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSkillRecommendation {
    pub primary_skill_id: String,
    pub primary_reason: String,
    pub recommended_detail: String,
    pub primary_candidates: Vec<RecommendedSkillItem>,
    pub addon_candidates: Vec<RecommendedSkillItem>,
    pub scope_stats: ReviewScopeStats,
}

fn contains_any(haystack_lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack_lower.contains(n))
}

fn pick_skill_name(skill: &SkillView, out_lang: &str) -> String {
    skill
        .name
        .get(out_lang)
        .or_else(|| skill.name.get("en-US"))
        .or_else(|| skill.name.get("zh-CN"))
        .or_else(|| skill.name.values().next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| skill.id.clone())
}

fn collect_skill_corpus(skill: &SkillView) -> String {
    let mut parts: Vec<String> = vec![skill.id.clone()];
    for v in skill.name.values() {
        parts.push(v.clone());
    }
    for v in skill.description.values() {
        parts.push(v.clone());
    }
    parts.join(" ")
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn extract_tokens(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut ascii_buf = String::new();
    let mut cjk_buf: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, set: &mut HashSet<String>| {
        if buf.len() >= 2 {
            set.insert(buf.clone());
        }
        buf.clear();
    };
    let flush_cjk = |buf: &mut Vec<char>, set: &mut HashSet<String>| {
        if buf.len() == 1 {
            set.insert(buf[0].to_string());
        } else if buf.len() >= 2 {
            for win in buf.windows(2) {
                let mut bg = String::with_capacity(6);
                bg.push(win[0]);
                bg.push(win[1]);
                set.insert(bg);
            }
        }
        buf.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk_buf, &mut out);
            ascii_buf.push(ch.to_ascii_lowercase());
        } else if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut out);
            cjk_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut out);
            flush_cjk(&mut cjk_buf, &mut out);
        }
    }
    flush_ascii(&mut ascii_buf, &mut out);
    flush_cjk(&mut cjk_buf, &mut out);
    out
}

fn token_overlap_score(query_tokens: &HashSet<String>, corpus_tokens: &HashSet<String>) -> i32 {
    if query_tokens.is_empty() || corpus_tokens.is_empty() {
        return 0;
    }
    query_tokens.intersection(corpus_tokens).count() as i32
}

struct ScopeSignals {
    stats: ReviewScopeStats,
    material_titles_text: String,
    has_scientific_signals: bool,
}

fn inspect_scope_signals(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
) -> AppResult<ScopeSignals> {
    if !matches!(scope_kind, "course" | "material" | "plan" | "section") {
        return Err(AppError::invalid_input(format!(
            "Unsupported scopeKind '{scope_kind}' for review skill recommendation"
        )));
    }

    let scope = resolve_scope_context_with_options(conn, scope_kind, scope_id, None, true)?;
    let material_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
    let total_pages: i64 = scope.materials.iter().map(|m| m.3.max(0) as i64).sum();
    let material_titles_text = scope
        .materials
        .iter()
        .map(|m| m.2.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    let mut kinds_set: BTreeSet<String> = BTreeSet::new();
    let mut sample_text = material_titles_text.clone();

    if !material_ids.is_empty() {
        let placeholders = vec!["?"; material_ids.len()].join(", ");
        let kind_sql = format!(
            "SELECT DISTINCT kind FROM material WHERE id IN ({placeholders}) AND deleted_at IS NULL"
        );
        let bind_kinds: Vec<SqlValue> = material_ids.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&kind_sql)?;
        let rows = stmt.query_map(params_from_iter(bind_kinds), |r| r.get::<_, String>(0))?;
        for r in rows {
            let k = r?.trim().to_ascii_lowercase();
            if !k.is_empty() {
                kinds_set.insert(k);
            }
        }

        let chunk_sql = format!(
            "SELECT text FROM chunk
             WHERE material_id IN ({placeholders})
             ORDER BY ord ASC
             LIMIT 24"
        );
        let bind_chunks: Vec<SqlValue> = material_ids.iter().cloned().map(SqlValue::Text).collect();
        let mut cstmt = conn.prepare(&chunk_sql)?;
        let crows = cstmt.query_map(params_from_iter(bind_chunks), |r| r.get::<_, String>(0))?;
        for r in crows {
            let txt = r?;
            let snippet: String = txt.chars().take(400).collect();
            sample_text.push(' ');
            sample_text.push_str(&snippet);
        }
    }

    let sample_lower = sample_text.to_ascii_lowercase();
    let has_formulas = contains_any(
        &sample_lower,
        &[
            "\\frac",
            "\\sum",
            "\\int",
            "\\sqrt",
            "\\alpha",
            "\\beta",
            "\\theta",
            "\\lambda",
            "$$",
            "theorem",
            "lemma",
            "corollary",
            "proof",
            "equation",
            "derivative",
            "integral",
            "eigenvalue",
            "matrix",
            "complexity",
            "o(n",
            "定理",
            "公式",
            "推导",
            "证明",
            "微积分",
            "微分",
            "积分",
            "矩阵",
            "概率",
            "方差",
            "复杂度",
            "引理",
        ],
    );

    let has_scientific_signals = contains_any(
        &sample_lower,
        &[
            "hypothesis",
            "experiment",
            "ablation",
            "p-value",
            "confidence interval",
            "control group",
            "statistical",
            "methodology",
            "clinical",
            "confounder",
            "bias",
            "实验",
            "假设检验",
            "对照组",
            "显著性",
            "置信区间",
            "偏倚",
            "混杂因素",
            "回归分析",
            "实证",
        ],
    );

    let mastery_list = build_mastery_summary_sorted(
        conn,
        scope.course_id.as_deref(),
        scope.material_id.as_deref(),
        scope.plan_id.as_deref(),
    )
    .unwrap_or_default();
    let weak_kp_count = mastery_list
        .iter()
        .filter(|kp| kp.tier == "weak" || kp.open_mistake_count > 0)
        .count();

    let mistake_course_id = if scope_kind == "plan" {
        None
    } else {
        scope.course_id.clone()
    };
    let open_mistake_count = mistakes_list(
        conn,
        &MistakeListFilter {
            course_id: mistake_course_id,
            material_id: scope.material_id.clone(),
            plan_id: scope.plan_id.clone(),
            kp_id: None,
            status: Some("open".to_string()),
            error_type: None,
        },
    )
    .map(|v| v.len())
    .unwrap_or(0);

    Ok(ScopeSignals {
        stats: ReviewScopeStats {
            material_count: scope.materials.len(),
            total_pages,
            section_count: scope.sections.len(),
            kinds: kinds_set.into_iter().collect(),
            has_formulas,
            weak_kp_count,
            open_mistake_count,
        },
        material_titles_text,
        has_scientific_signals,
    })
}

pub fn recommend_review_skills(
    conn: &Connection,
    req: &ReviewSkillRecommendRequest,
) -> AppResult<ReviewSkillRecommendation> {
    let scope_kind = req.scope_kind.trim();
    let scope_id = req.scope_id.trim();
    if scope_id.is_empty() {
        return Err(AppError::invalid_input("scopeId cannot be empty"));
    }

    let app_settings = settings::get_settings(conn)?;
    let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
    let is_zh = out_lang.eq_ignore_ascii_case("zh-CN");

    let signals = inspect_scope_signals(conn, scope_kind, scope_id)?;
    let stats = &signals.stats;

    let goal_raw = req.goal_hint.as_deref().unwrap_or("").trim();
    let goal_lower = goal_raw.to_ascii_lowercase();
    let goal_tokens = extract_tokens(goal_raw);
    let context_tokens = extract_tokens(&format!("{} {}", goal_raw, signals.material_titles_text));
    let review_intent_tokens = extract_tokens(
        "复习 复习文档 总结 提纲 笔记 考前 冲刺 速记 自测 考点 review study guide summary exam revision notes",
    );

    let wants_cram = contains_any(
        &goal_lower,
        &[
            "速记",
            "一页纸",
            "冲刺",
            "考前",
            "临时",
            "背诵",
            "高频",
            "cram",
            "cheat",
            "one-page",
            "one page",
            "last-minute",
            "last minute",
            "sprint",
        ],
    );
    let wants_lecture = contains_any(
        &goal_lower,
        &[
            "讲义",
            "逐章精讲",
            "教材精讲",
            "详细推导",
            "从零学",
            "lecture",
            "detailed notes",
            "walkthrough",
            "teach",
        ],
    );
    let wants_visual = contains_any(
        &goal_lower,
        &[
            "导图",
            "思维导图",
            "流程图",
            "图表",
            "可视化",
            "脉络",
            "mermaid",
            "diagram",
            "visual",
            "mindmap",
            "flowchart",
            "map",
        ],
    );
    let wants_adhd = contains_any(
        &goal_lower,
        &[
            "专注",
            "分段",
            "微步骤",
            "清单",
            "简明",
            "减负",
            "adhd",
            "chunk",
            "checklist",
            "digestible",
            "roadmap",
            "bite-size",
        ],
    );
    let wants_reflection = contains_any(
        &goal_lower,
        &[
            "自测",
            "追问",
            "反思",
            "易错",
            "问答",
            "recall",
            "quiz",
            "reflect",
            "question",
            "verify",
            "discern",
        ],
    );
    let wants_obsidian = contains_any(
        &goal_lower,
        &["obsidian", "双链", "笔记库", "wikilink", "pkm", "vault"],
    );
    let wants_polish = contains_any(
        &goal_lower,
        &[
            "润色",
            "通顺",
            "去ai",
            "去 ai",
            "自然",
            "可读",
            "humanize",
            "polish",
            "readable",
            "natural",
        ],
    );
    let wants_critical = contains_any(
        &goal_lower,
        &[
            "批判",
            "实验",
            "论证",
            "偏倚",
            "证据",
            "critical",
            "bias",
            "experiment",
            "evidence",
            "scientific",
        ],
    );
    let wants_socratic = contains_any(
        &goal_lower,
        &["头脑风暴", "苏格拉底", "brainstorm", "socratic"],
    );
    let wants_research_style = contains_any(
        &goal_lower,
        &["综述", "论文写作", "literature review", "research paper"],
    );
    let wants_brief = contains_any(
        &goal_lower,
        &["简版", "速览", "精简", "快速", "brief", "quick", "short", "concise"],
    );
    let wants_deep = contains_any(
        &goal_lower,
        &[
            "精讲",
            "深入",
            "深度",
            "完整推导",
            "证明",
            "deep",
            "thorough",
            "rigorous",
            "proof",
        ],
    );

    let all_skills = skill_list(conn)?;

    // 1. Score & rank primary review document skills.
    let mut primary_candidates: Vec<RecommendedSkillItem> = Vec::new();
    for skill in &all_skills {
        if skill.output_type != "document" {
            continue;
        }
        if !skill.scope.iter().any(|s| s == scope_kind) {
            continue;
        }
        if !matches!(skill.stage.as_str(), "review" | "learn" | "any") {
            continue;
        }

        let is_core_primary = matches!(
            skill.id.as_str(),
            "ks.review.study-guide" | "ks.review.cram-sheet" | "ks.learn.lecture-notes"
        );
        let is_user_custom = matches!(skill.source.as_str(), "custom" | "skill_md");

        if !is_core_primary && !is_user_custom {
            continue;
        }
        if !skill.enabled {
            continue;
        }

        let name = pick_skill_name(skill, &out_lang);
        let (score, reason) = match skill.id.as_str() {
            "ks.review.study-guide" => {
                let mut s = 92;
                if stats.material_count >= 2 || stats.total_pages >= 20 || stats.section_count >= 3 {
                    s += 14;
                }
                if !wants_cram && !wants_lecture {
                    s += 8;
                }
                if stats.has_formulas {
                    s += 4;
                }
                let r = if stats.material_count >= 2 {
                    if is_zh {
                        format!(
                            "检测到 {} 份课件/资料（共 {} 页），采用分单元考点提炼输出考点依据说明、4 列考试地图、6 项核心考点卡片与考前速查冲刺包。",
                            stats.material_count, stats.total_pages
                        )
                    } else {
                        format!(
                            "Covers all {} imported materials ({} pages) via unit-level FinalSkill exam-point cards, evidence transparency, 4-column exam map, cheat sheet, and active-recall checks.",
                            stats.material_count, stats.total_pages
                        )
                    }
                } else if stats.total_pages >= 20 || stats.section_count >= 3 {
                    if is_zh {
                        format!(
                            "针对长教材/资料（{} 页 / {} 个章节）分单元构建 6 项核心考点卡片、4 列考试地图、速查冲刺表与教师评分式自测卡，精简高密且不截断。",
                            stats.total_pages, stats.section_count
                        )
                    } else {
                        format!(
                            "Built for multi-section materials ({} pages / {} sections): distills concise 6-field exam-point cards, 4-column exam map, cheat sheet, and rubric-backed recall checks without truncation.",
                            stats.total_pages, stats.section_count
                        )
                    }
                } else if is_zh {
                    "按 FinalSkill 考点驱动法生成「考点依据 + 4 列考试地图 + 6 项核心考点卡片 + 速查表与自测卡」高密度复习包。".to_string()
                } else {
                    "Produces a concise FinalSkill exam-point review pack with evidence transparency, 4-column exam map, 6-field topic cards, cheat sheet, and rubric-backed recall checks.".to_string()
                };
                (s, r)
            }
            "ks.review.cram-sheet" => {
                let mut s = 74;
                if wants_cram {
                    s += 46;
                }
                if stats.weak_kp_count > 0 || stats.open_mistake_count > 0 {
                    s += 10;
                }
                if stats.material_count == 1 && stats.total_pages > 0 && stats.total_pages <= 12 {
                    s += 8;
                }
                let r = if wants_cram {
                    if is_zh {
                        "契合考前极速冲刺需求，一页浓缩必背公式与成立条件、错误直觉→正确规则避坑单及 24h 抢分清单。".to_string()
                    } else {
                        "Best match for rapid exam cramming: condenses must-know formulas, preconditions, wrong-intuition -> correct-rule traps, and a 24h triage checklist onto one page.".to_string()
                    }
                } else if stats.weak_kp_count > 0 || stats.open_mistake_count > 0 {
                    if is_zh {
                        format!(
                            "检测到 {} 个薄弱知识点与 {} 道未解决错题，输出一页高密度必背公式、易错纠偏规则与考前 24h 抢分清单。",
                            stats.weak_kp_count, stats.open_mistake_count
                        )
                    } else {
                        format!(
                            "Prioritizes your {} weak topics and {} open mistakes into a one-page formula table, trap-correction rules, and 24h triage checklist.",
                            stats.weak_kp_count, stats.open_mistake_count
                        )
                    }
                } else if is_zh {
                    "高密度考前速查单，一页汇总必背公式成立条件、易混判据纠偏与最后 24h 抢分清单。".to_string()
                } else {
                    "Ultra-dense one-page exam cheat sheet covering formulas, preconditions, trap-correction rules, and a final 24h triage checklist.".to_string()
                };
                (s, r)
            }
            "ks.learn.lecture-notes" => {
                let mut s = 62;
                if wants_lecture {
                    s += 54;
                }
                if stats.has_formulas && wants_deep {
                    s += 8;
                }
                let r = if is_zh {
                    "逐章模块化梳理核心结论、概念方法卡片、易混对比表与关键推导骨架，适合夯实基础。".to_string()
                } else {
                    "Modular chapter-by-chapter concept and formula cards, comparison tables, and derivation skeletons for solid understanding.".to_string()
                };
                (s, r)
            }
            _ => {
                let corpus_tokens = extract_tokens(&collect_skill_corpus(skill));
                let goal_hits = token_overlap_score(&goal_tokens, &corpus_tokens);
                let review_hits = token_overlap_score(&review_intent_tokens, &corpus_tokens);
                let mut s = 55;
                if skill.stage == "review" {
                    s += 22;
                }
                s += (review_hits * 5).min(20);
                s += (goal_hits * 12).min(45);
                let r = if is_zh {
                    "自定义 / 导入的文档 Skill，已匹配当前学习范围，可直接用于生成个性化复习文档。".to_string()
                } else {
                    "Custom / imported document skill compatible with this scope for tailored review output.".to_string()
                };
                (s, r)
            }
        };

        primary_candidates.push(RecommendedSkillItem {
            skill_id: skill.id.clone(),
            name,
            source: skill.source.clone(),
            enabled: skill.enabled,
            auto_selected: false,
            reason,
            score,
        });
    }

    primary_candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.skill_id.cmp(&b.skill_id))
    });

    if let Some(first) = primary_candidates.first_mut() {
        first.auto_selected = true;
    }

    let (primary_skill_id, primary_reason) = primary_candidates
        .first()
        .map(|p| (p.skill_id.clone(), p.reason.clone()))
        .unwrap_or_else(|| {
            (
                "ks.review.study-guide".to_string(),
                if is_zh {
                    "系统梳理导入资料并生成复习文档。".to_string()
                } else {
                    "Synthesize imported materials into a review study guide.".to_string()
                },
            )
        });

    // 2. Score & rank companion add-on skills suitable for review documents.
    let mut addon_candidates: Vec<RecommendedSkillItem> = Vec::new();
    for skill in &all_skills {
        if skill.id == primary_skill_id {
            continue;
        }
        if !matches!(skill.source.as_str(), "community" | "custom" | "skill_md") {
            continue;
        }
        if !skill.scope.iter().any(|s| s == scope_kind) {
            continue;
        }
        if !matches!(skill.stage.as_str(), "review" | "any") {
            continue;
        }

        let category = skill
            .attribution
            .as_ref()
            .map(|a| a.category.as_str())
            .unwrap_or("");
        if category == "tutor-socratic" && !wants_socratic {
            continue;
        }
        if category == "research" && !wants_research_style {
            continue;
        }
        // Keep language-appropriate humanizer only.
        if skill.id == "community.humanizer" && is_zh {
            continue;
        }
        if skill.id == "community.humanizer-zh" && !is_zh {
            continue;
        }

        let name = pick_skill_name(skill, &out_lang);
        let (score, reason) = match skill.id.as_str() {
            "community.markdown-mermaid-writing" => {
                let mut s = 86;
                if wants_visual {
                    s += 18;
                }
                if stats.material_count >= 2 || stats.section_count >= 3 || stats.total_pages >= 15 {
                    s += 8;
                }
                let r = if is_zh {
                    "强化跨章节 Mermaid 知识脉络图、流程图与对比结构图，让复习框架一目了然。".to_string()
                } else {
                    "Enhances review guides with clean Mermaid concept maps, flowcharts, and comparison diagrams.".to_string()
                };
                (s, r)
            }
            "community.i-have-adhd" => {
                let mut s = 80;
                if wants_adhd {
                    s += 20;
                }
                if stats.total_pages >= 20 || stats.material_count >= 2 {
                    s += 10;
                }
                let r = if is_zh {
                    "结论先行、每组 ≤5 项并附具体耗时预估，大幅降低复习厚课本与多份课件的认知负担。".to_string()
                } else {
                    "Answer-first framing, <=5 items per group, and concrete time estimates to reduce cognitive load across dense courseware.".to_string()
                };
                (s, r)
            }
            "community.discernment-nudge" => {
                let mut s = 74;
                if wants_reflection {
                    s += 22;
                }
                if stats.open_mistake_count > 0 {
                    s += 8;
                }
                let r = if is_zh {
                    "在关键复习节点补充审辨追问与假设核查，强化主动回忆与易混边界辨析。".to_string()
                } else {
                    "Adds targeted critical follow-up questions to probe assumptions and strengthen active recall.".to_string()
                };
                (s, r)
            }
            "community.humanizer-zh" | "community.humanizer" => {
                let mut s = 72;
                if wants_polish {
                    s += 24;
                }
                let r = if is_zh {
                    "去除模板化 AI 表达，在严格保留公式与原文引用的前提下让复习文档更精炼好读。".to_string()
                } else {
                    "Removes templated AI phrasing so study notes read naturally while strictly preserving formulas and citations.".to_string()
                };
                (s, r)
            }
            "community.obsidian-markdown" => {
                let mut s = 64;
                if wants_obsidian {
                    s += 32;
                }
                let r = if is_zh {
                    "补充 Obsidian 双向链接、折叠 Callout 与 YAML 属性标签，方便导出后直接沉淀到个人知识库。".to_string()
                } else {
                    "Formats with Obsidian wikilinks, callouts, tags, and YAML frontmatter for seamless PKM vault export.".to_string()
                };
                (s, r)
            }
            "community.scientific-critical-thinking" => {
                let mut s = 58;
                if wants_critical {
                    s += 28;
                }
                if signals.has_scientific_signals {
                    s += 20;
                }
                let r = if is_zh {
                    "引入证据评估与逻辑偏倚核查视角，适合偏实证、实验设计或研究方法类课程复习。".to_string()
                } else {
                    "Adds evidence evaluation and bias/fallacy checks for empirical, experimental, or methodology courses.".to_string()
                };
                (s, r)
            }
            _ => {
                let corpus_tokens = extract_tokens(&collect_skill_corpus(skill));
                let goal_hits = token_overlap_score(&goal_tokens, &corpus_tokens);
                let ctx_hits = token_overlap_score(&context_tokens, &corpus_tokens);
                let review_hits = token_overlap_score(&review_intent_tokens, &corpus_tokens);
                let mut s = 68;
                if skill.stage == "review" {
                    s += 16;
                }
                if skill.enabled {
                    s += 8;
                }
                s += (review_hits * 5).min(15);
                s += (ctx_hits * 4).min(12);
                s += (goal_hits * 12).min(36);
                let r = if is_zh {
                    "你已安装的自定义 / SKILL.md 增强规范，可叠加到本次复习文档生成中。".to_string()
                } else {
                    "Your installed custom / SKILL.md skill, ready to layer onto this review guide.".to_string()
                };
                (s, r)
            }
        };

        addon_candidates.push(RecommendedSkillItem {
            skill_id: skill.id.clone(),
            name,
            source: skill.source.clone(),
            enabled: skill.enabled,
            auto_selected: false,
            reason,
            score,
        });
    }

    addon_candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.enabled.cmp(&a.enabled))
            .then_with(|| a.skill_id.cmp(&b.skill_id))
    });
    addon_candidates.truncate(MAX_ADDON_CANDIDATES);

    let mut auto_count = 0usize;
    for item in &mut addon_candidates {
        if auto_count < MAX_AUTO_SELECTED_ADDONS && item.score >= 80 {
            item.auto_selected = true;
            auto_count += 1;
        }
    }

    let recommended_detail = if wants_brief {
        "brief".to_string()
    } else if wants_deep {
        "deep".to_string()
    } else {
        "standard".to_string()
    };

    Ok(ReviewSkillRecommendation {
        primary_skill_id,
        primary_reason,
        recommended_detail,
        primary_candidates,
        addon_candidates,
        scope_stats: signals.stats,
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::open_memory;
    use crate::skills::loader::{
        SaveCustomSkillInput, seed_builtin_skills, seed_community_skills, skill_save_custom,
    };

    fn seed_course_with_materials(
        conn: &Connection,
        course_id: &str,
        materials: &[(&str, &str, &str, i32, &str)],
    ) {
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES (?1, 'Algorithms', 0, 1000, 1000)",
            [course_id],
        )
        .unwrap();
        for (idx, (mid, kind, title, pages, text)) in materials.iter().enumerate() {
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ready', 1000, 1000)",
                params![mid, course_id, kind, title, format!("/tmp/{mid}.{kind}"), format!("sha_{mid}"), pages],
            )
            .unwrap();
            let sid = format!("sec_{mid}");
            conn.execute(
                "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
                 VALUES (?1, ?2, ?3, 1, ?4, 1, ?5)",
                params![sid, mid, title, idx as i64, pages],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, ?2, ?3, 0, 1, ?4, ?5, 120)",
                params![format!("ck_{mid}"), mid, sid, pages, text],
            )
            .unwrap();
        }
    }

    #[test]
    fn recommends_study_guide_and_mermaid_adhd_for_multi_slide_courseware() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        seed_course_with_materials(
            &conn,
            "c_slides",
            &[
                ("m1", "pptx", "Lecture 1 Sorting", 22, "Merge sort complexity O(n log n) theorem"),
                ("m2", "pptx", "Lecture 2 Dynamic Programming", 28, "Bellman equation \\frac{a}{b} optimal substructure"),
                ("m3", "pptx", "Lecture 3 Graphs", 25, "Dijkstra shortest path algorithm"),
            ],
        );

        let rec = recommend_review_skills(
            &conn,
            &ReviewSkillRecommendRequest {
                scope_kind: "course".to_string(),
                scope_id: "c_slides".to_string(),
                out_lang: Some("zh-CN".to_string()),
                goal_hint: None,
            },
        )
        .unwrap();

        assert_eq!(rec.primary_skill_id, "ks.review.study-guide");
        assert_eq!(rec.recommended_detail, "standard");
        assert_eq!(rec.scope_stats.material_count, 3);
        assert_eq!(rec.scope_stats.total_pages, 75);
        assert!(rec.scope_stats.has_formulas);

        let auto_addons: Vec<&str> = rec
            .addon_candidates
            .iter()
            .filter(|a| a.auto_selected)
            .map(|a| a.skill_id.as_str())
            .collect();
        assert!(auto_addons.contains(&"community.markdown-mermaid-writing"));
        assert!(auto_addons.contains(&"community.i-have-adhd"));
        assert!(
            rec.addon_candidates
                .iter()
                .any(|a| a.skill_id == "community.humanizer-zh")
        );
        assert!(
            !rec.addon_candidates
                .iter()
                .any(|a| a.skill_id == "community.humanizer")
        );
    }

    #[test]
    fn goal_hint_switches_primary_to_cram_sheet_and_respects_en_us_humanizer() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        seed_course_with_materials(
            &conn,
            "c_textbook",
            &[(
                "m1",
                "pdf",
                "Linear Algebra Textbook",
                180,
                "Theorem 1: Eigenvalues and eigenvectors proof",
            )],
        );

        let rec = recommend_review_skills(
            &conn,
            &ReviewSkillRecommendRequest {
                scope_kind: "material".to_string(),
                scope_id: "m1".to_string(),
                out_lang: Some("en-US".to_string()),
                goal_hint: Some("last-minute exam cram sheet, concise and natural polish".to_string()),
            },
        )
        .unwrap();

        assert_eq!(rec.primary_skill_id, "ks.review.cram-sheet");
        assert_eq!(rec.recommended_detail, "brief");
        assert!(
            rec.addon_candidates
                .iter()
                .any(|a| a.skill_id == "community.humanizer")
        );
        assert!(
            !rec.addon_candidates
                .iter()
                .any(|a| a.skill_id == "community.humanizer-zh")
        );
    }

    #[test]
    fn surfaces_custom_review_skill_as_top_recommendation() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        seed_course_with_materials(
            &conn,
            "c_custom",
            &[("m1", "pdf", "Signals & Systems", 60, "Fourier transform formula")],
        );

        skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.cornell-review".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("review".to_string()),
                scope: Some(vec!["course".to_string(), "material".to_string()]),
                name: Some(std::collections::HashMap::from([
                    ("zh-CN".to_string(), "康奈尔复习笔记法".to_string()),
                    ("en-US".to_string(), "Cornell Review Notes".to_string()),
                ])),
                description: Some(std::collections::HashMap::from([
                    ("zh-CN".to_string(), "按照康奈尔三栏法输出复习提纲与自测线索。".to_string()),
                    ("en-US".to_string(), "Structure review notes with Cornell cue column and summary.".to_string()),
                ])),
                detail_enabled: Some(true),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: std::collections::HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n按康奈尔三栏法整理复习文档。\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nOrganize review notes using Cornell format.\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();

        let rec = recommend_review_skills(
            &conn,
            &ReviewSkillRecommendRequest {
                scope_kind: "course".to_string(),
                scope_id: "c_custom".to_string(),
                out_lang: Some("zh-CN".to_string()),
                goal_hint: Some("使用康奈尔复习笔记法整理".to_string()),
            },
        )
        .unwrap();

        assert!(
            rec.primary_candidates
                .iter()
                .any(|p| p.skill_id == "custom.cornell-review"),
            "custom review document skill must appear in primary candidates"
        );
        assert_eq!(rec.primary_skill_id, "custom.cornell-review");
    }
}
