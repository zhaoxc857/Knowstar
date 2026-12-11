use std::collections::BTreeMap;

use rusqlite::{Connection, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::skills::executor::resolve_scope_context_with_options;

pub const GENERATABLE_QUESTION_TYPES: [&str; 6] = [
    "single_choice",
    "multi_choice",
    "fill_blank",
    "short_answer",
    "calculation",
    "proof",
];

pub const FOCUS_DIMENSIONS: [&str; 6] = [
    "concept_recall",
    "conceptual_comparison",
    "derivation_calculation",
    "rigorous_proof",
    "case_essay_analysis",
    "applied_problem_solving",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubjectWeightMatrixInput {
    #[serde(default)]
    pub question_type_weights: BTreeMap<String, f64>,
    #[serde(default)]
    pub focus_dimension_weights: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TypeAllocationItem {
    pub kind: String,
    pub label: String,
    pub count: u32,
    pub weight_pct: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FocusWeightItem {
    pub dimension: String,
    pub label: String,
    pub weight_pct: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedSubjectMatrix {
    pub profile_id: String,
    pub profile_label: String,
    pub auto_detected: bool,
    pub guidance: String,
    pub type_allocation: Vec<TypeAllocationItem>,
    pub focus_weights: Vec<FocusWeightItem>,
    pub effective_question_types: Vec<String>,
}

struct ProfilePreset {
    id: &'static str,
    label_zh: &'static str,
    label_en: &'static str,
    guidance_zh: &'static str,
    guidance_en: &'static str,
    type_weights: [(&'static str, f64); 6],
    focus_weights: [(&'static str, f64); 6],
}

const PRESETS: &[ProfilePreset] = &[
    ProfilePreset {
        id: "stem_math",
        label_zh: "偏理科 · 数理推导",
        label_en: "STEM · Math & Theory",
        guidance_zh: "本学科偏数理推导：重点考察公式推导、定量计算、定理条件与边界验证、严密证明及易错符号辨析；计算题与证明题须给出清晰分步评分细则与严谨数学表达。",
        guidance_en: "STEM Math/Theory profile: emphasize mathematical derivation, quantitative calculation, theorem hypotheses/edge cases, and rigorous proofs with step-by-step rubrics.",
        type_weights: [
            ("single_choice", 0.20),
            ("multi_choice", 0.05),
            ("fill_blank", 0.15),
            ("short_answer", 0.10),
            ("calculation", 0.30),
            ("proof", 0.20),
        ],
        focus_weights: [
            ("concept_recall", 0.08),
            ("conceptual_comparison", 0.17),
            ("derivation_calculation", 0.35),
            ("rigorous_proof", 0.25),
            ("case_essay_analysis", 0.00),
            ("applied_problem_solving", 0.15),
        ],
    },
    ProfilePreset {
        id: "stem_engineering",
        label_zh: "偏工科 · 算法与工程",
        label_en: "Engineering & Computing",
        guidance_zh: "本学科偏工程与算法：重点考察核心原理对比、复杂度/参数定量计算、算法流程与边界条件、以及实际工程应用场景分析，兼顾概念辨析与动手演算。",
        guidance_en: "Engineering & CS profile: emphasize algorithm/system tradeoffs, complexity and parameter calculations, edge-case behavior, and applied engineering scenarios.",
        type_weights: [
            ("single_choice", 0.25),
            ("multi_choice", 0.15),
            ("fill_blank", 0.10),
            ("short_answer", 0.20),
            ("calculation", 0.25),
            ("proof", 0.05),
        ],
        focus_weights: [
            ("concept_recall", 0.12),
            ("conceptual_comparison", 0.23),
            ("derivation_calculation", 0.25),
            ("rigorous_proof", 0.05),
            ("case_essay_analysis", 0.05),
            ("applied_problem_solving", 0.30),
        ],
    },
    ProfilePreset {
        id: "humanities",
        label_zh: "偏文科 · 文史哲法",
        label_en: "Humanities & Law",
        guidance_zh: "本学科偏人文社科/文史哲法：重点考察核心史实/观点/法条准确识记、不同流派或制度的对比辨析、结合材料的分析与条理化论述；不出无意义的纯计算或数学证明题。",
        guidance_en: "Humanities & Law profile: emphasize historical/textual/statutory accuracy, comparative analysis across perspectives, and structured essay/case reasoning; avoid artificial math calculation/proof questions.",
        type_weights: [
            ("single_choice", 0.25),
            ("multi_choice", 0.20),
            ("fill_blank", 0.15),
            ("short_answer", 0.40),
            ("calculation", 0.00),
            ("proof", 0.00),
        ],
        focus_weights: [
            ("concept_recall", 0.25),
            ("conceptual_comparison", 0.30),
            ("derivation_calculation", 0.00),
            ("rigorous_proof", 0.00),
            ("case_essay_analysis", 0.35),
            ("applied_problem_solving", 0.10),
        ],
    },
    ProfilePreset {
        id: "social_science",
        label_zh: "偏社科 · 经管商科",
        label_en: "Social Science & Economics",
        guidance_zh: "本学科偏经管社科：重点考察理论模型与现实案例结合分析、政策/机制因果推理、多维概念对比，并适度搭配指标核算或定量分析题。",
        guidance_en: "Social Science & Economics profile: emphasize case/policy analysis, causal mechanism reasoning, conceptual comparison, and moderate quantitative indicator calculations.",
        type_weights: [
            ("single_choice", 0.25),
            ("multi_choice", 0.20),
            ("fill_blank", 0.10),
            ("short_answer", 0.30),
            ("calculation", 0.15),
            ("proof", 0.00),
        ],
        focus_weights: [
            ("concept_recall", 0.15),
            ("conceptual_comparison", 0.25),
            ("derivation_calculation", 0.20),
            ("rigorous_proof", 0.00),
            ("case_essay_analysis", 0.30),
            ("applied_problem_solving", 0.10),
        ],
    },
    ProfilePreset {
        id: "medicine_bio",
        label_zh: "医学与生命科学",
        label_en: "Medicine & Life Sciences",
        guidance_zh: "本学科偏医学与生命科学：重点考察生理/病理机制、关键术语与鉴别诊断、临床或实验情境应用分析，注重精准辨析易混概念与症状/通路差异。",
        guidance_en: "Medicine & Life Sciences profile: emphasize physiological/pathological mechanisms, terminology precision, differential comparisons, and clinical/experimental scenarios.",
        type_weights: [
            ("single_choice", 0.35),
            ("multi_choice", 0.25),
            ("fill_blank", 0.15),
            ("short_answer", 0.25),
            ("calculation", 0.00),
            ("proof", 0.00),
        ],
        focus_weights: [
            ("concept_recall", 0.30),
            ("conceptual_comparison", 0.35),
            ("derivation_calculation", 0.05),
            ("rigorous_proof", 0.00),
            ("case_essay_analysis", 0.20),
            ("applied_problem_solving", 0.10),
        ],
    },
];

fn find_preset(id: &str) -> Option<&'static ProfilePreset> {
    let norm = id.trim().to_ascii_lowercase();
    PRESETS.iter().find(|p| p.id == norm)
}

fn kind_label(kind: &str, is_zh: bool) -> &'static str {
    match (kind, is_zh) {
        ("single_choice", true) => "单选题",
        ("multi_choice", true) => "多选题",
        ("fill_blank", true) => "填空题",
        ("short_answer", true) => "简答/论述题",
        ("calculation", true) => "计算题",
        ("proof", true) => "证明题",
        ("single_choice", false) => "Single choice",
        ("multi_choice", false) => "Multi-select",
        ("fill_blank", false) => "Fill in the blank",
        ("short_answer", false) => "Short answer / Essay",
        ("calculation", false) => "Calculation",
        ("proof", false) => "Proof",
        _ => "Question",
    }
}

fn dimension_label(dim: &str, is_zh: bool) -> &'static str {
    match (dim, is_zh) {
        ("concept_recall", true) => "概念与基础识记",
        ("conceptual_comparison", true) => "原理辨析与对比",
        ("derivation_calculation", true) => "公式推导与定量计算",
        ("rigorous_proof", true) => "定理证明与逻辑严密性",
        ("case_essay_analysis", true) => "材料/案例分析与综合论述",
        ("applied_problem_solving", true) => "工程/实践场景应用",
        ("concept_recall", false) => "Concept & factual recall",
        ("conceptual_comparison", false) => "Conceptual comparison & distinction",
        ("derivation_calculation", false) => "Formula derivation & calculation",
        ("rigorous_proof", false) => "Theorem proof & logical rigor",
        ("case_essay_analysis", false) => "Case / textual analysis & essay",
        ("applied_problem_solving", false) => "Applied & engineering problem solving",
        _ => "Focus",
    }
}

fn count_keyword_matches(lower: &str, kw: &str) -> usize {
    if kw.is_empty() {
        return 0;
    }
    let bytes = lower.as_bytes();
    let kw_bytes = kw.as_bytes();
    let check_left = kw_bytes[0].is_ascii_alphanumeric();
    let check_right = kw.is_ascii() && kw_bytes[kw_bytes.len() - 1].is_ascii_alphanumeric();
    if !check_left && !check_right {
        return lower.matches(kw).count();
    }

    let mut count = 0usize;
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(kw) {
        let start = from + rel;
        let end = start + kw.len();
        let left_ok = !check_left || start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = if !check_right || end == bytes.len() || !bytes[end].is_ascii_alphanumeric() {
            true
        } else if kw.len() >= 3 && bytes[end] == b's' {
            end + 1 == bytes.len() || !bytes[end + 1].is_ascii_alphanumeric()
        } else if kw.len() >= 3 && end + 1 < bytes.len() && &bytes[end..end + 2] == b"es" {
            end + 2 == bytes.len() || !bytes[end + 2].is_ascii_alphanumeric()
        } else {
            false
        };
        if left_ok && right_ok {
            count += 1;
        }
        let step = lower[start..].chars().next().map_or(1, char::len_utf8);
        from = start + step;
    }
    count
}

/// Deterministic keyword-based discipline classifier over course/material/section/chunk text.
pub fn infer_subject_profile_from_text(sample_text: &str) -> &'static str {
    let lower = sample_text.to_ascii_lowercase();

    let score_keywords = |kws: &[&str]| -> usize {
        kws.iter()
            .map(|kw| count_keyword_matches(&lower, kw).min(6))
            .sum()
    };

    let math_score = score_keywords(&[
        "定理", "证明", "微积分", "导数", "积分", "矩阵", "特征值", "概率", "随机变量",
        "大数定律", "中心极限定理", "级数", "微分方程", "线性代数", "复变", "泛函",
        "量子", "力学", "电磁", "热力学", "傅里叶", "拉普拉斯", "z变换", "dft", "fft",
        "theorem", "proof", "integral", "derivative", "eigenvalue", "matrix", "probability",
        "calculus", "differential", "fourier", "laplace", "physics", "algebra",
    ]);
    let eng_score = score_keywords(&[
        "算法", "数据结构", "复杂度", "操作系统", "计算机网络", "编译", "数据库", "电路",
        "信号", "系统", "滤波器", "蝶形", "芯片", "dsp", "matlab", "控制", "架构",
        "协议", "机器学习", "神经网络", "软件工程", "通信", "编码",
        "algorithm", "complexity", "operating system", "network", "database", "compiler",
        "circuit", "signal", "filter", "butterfly", "architecture", "protocol", "engineering",
    ]);
    let humanities_score = score_keywords(&[
        "历史", "朝代", "文献", "哲学", "伦理", "美学", "文学", "诗歌", "小说", "修辞",
        "法学", "宪法", "民法", "刑法", "法条", "判例", "政治", "思想史", "史料", "宗教",
        "主义", "革命", "条约", "艺术史", "语言学", "语法",
        "history", "philosophy", "literature", "ethics", "law", "constitution", "statute",
        "dynasty", "treaty", "ideology", "rhetoric", "historiography", "jurisprudence",
    ]);
    let social_score = score_keywords(&[
        "经济学", "宏观", "微观", "供给", "需求", "弹性", "货币", "财政", "金融", "会计",
        "财务", "管理学", "战略", "营销", "市场", "商业模式", "博弈", "社会学", "心理学",
        "组织行为", "通货膨胀", "gdp", "资产负债",
        "economics", "macroeconomic", "microeconomic", "inflation", "monetary", "fiscal",
        "finance", "accounting", "management", "marketing", "sociology", "psychology",
    ]);
    let med_score = score_keywords(&[
        "解剖", "生理", "病理", "药理", "临床", "细胞", "基因", "蛋白质", "代谢", "免疫",
        "神经", "心血管", "肿瘤", "诊断", "治疗", "综合征", "抗生素", "微生物", "病毒",
        "anatomy", "physiology", "pathology", "pharmacology", "clinical", "cell", "gene",
        "protein", "metabolism", "immune", "diagnosis", "syndrome", "biology", "medicine",
    ]);

    let candidates = [
        ("stem_math", math_score),
        ("stem_engineering", eng_score),
        ("humanities", humanities_score),
        ("social_science", social_score),
        ("medicine_bio", med_score),
    ];

    let best = candidates.iter().max_by_key(|(_, s)| *s).copied();
    match best {
        Some((id, score)) if score > 0 => id,
        _ => "stem_engineering",
    }
}

fn collect_scope_sample_text(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    section_ids: Option<&[String]>,
) -> String {
    let Ok(scope) =
        resolve_scope_context_with_options(conn, scope_kind, scope_id, section_ids, true)
    else {
        return String::new();
    };

    let has_section_filter =
        section_ids.is_some_and(|ids| ids.iter().any(|s| !s.trim().is_empty()));

    let mut buf = String::new();
    if has_section_filter {
        let mut active_sec_ids: Vec<String> =
            scope.sections.iter().map(|s| s.id.clone()).collect();
        if active_sec_ids.is_empty()
            && let Some(raw_ids) = section_ids
        {
            for raw in raw_ids {
                let tr = raw.trim();
                if !tr.is_empty() && !active_sec_ids.iter().any(|e| e == tr) {
                    active_sec_ids.push(tr.to_string());
                }
            }
        }
        for sec in scope.sections.iter().take(24) {
            buf.push_str(&sec.title);
            buf.push('\n');
        }
        let mut sampled_chunks = 0usize;
        for batch in active_sec_ids.chunks(200) {
            if sampled_chunks >= 18 {
                break;
            }
            let ph = vec!["?"; batch.len()].join(", ");
            let rem = (18 - sampled_chunks) as i64;
            let sql = format!(
                "SELECT c.text
                 FROM chunk c
                 JOIN material m ON m.id = c.material_id
                 WHERE c.section_id IN ({ph}) AND m.deleted_at IS NULL
                 ORDER BY c.ord ASC
                 LIMIT ?"
            );
            let mut bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
            bind.push(SqlValue::Integer(rem));
            if let Ok(mut stmt) = conn.prepare(&sql)
                && let Ok(rows) = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))
            {
                for r in rows.flatten() {
                    let snippet: String = r.chars().take(400).collect();
                    buf.push_str(&snippet);
                    buf.push('\n');
                    sampled_chunks += 1;
                }
            }
        }
        if buf.trim().is_empty() {
            buf.push_str(&scope.default_title);
            buf.push('\n');
        }
        return buf;
    }

    buf.push_str(&scope.default_title);
    buf.push('\n');
    for (_, _, title, _, _) in &scope.materials {
        buf.push_str(title);
        buf.push('\n');
    }
    for sec in scope.sections.iter().take(24) {
        buf.push_str(&sec.title);
        buf.push('\n');
    }
    for (mid, _, _, _, _) in scope.materials.iter().take(3) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT text FROM chunk WHERE material_id = ?1 ORDER BY ord ASC LIMIT 6",
        ) && let Ok(rows) = stmt.query_map([mid], |r| r.get::<_, String>(0))
        {
            for r in rows.flatten() {
                let snippet: String = r.chars().take(400).collect();
                buf.push_str(&snippet);
                buf.push('\n');
            }
        }
    }
    buf
}

fn normalize_weights(raw: &BTreeMap<String, f64>, keys: &[&str]) -> BTreeMap<String, f64> {
    let mut cleaned = BTreeMap::new();
    let mut sum = 0.0_f64;
    for &k in keys {
        let v = raw.get(k).copied().unwrap_or(0.0);
        let safe = if v.is_finite() && v > 0.0 { v } else { 0.0 };
        cleaned.insert(k.to_string(), safe);
        sum += safe;
    }
    if sum > 0.0 {
        for v in cleaned.values_mut() {
            *v /= sum;
        }
    }
    cleaned
}

/// Allocates `total_count` questions across candidate types using Largest Remainder Method.
pub fn allocate_question_counts(
    total_count: u32,
    requested_types: &[String],
    weights: &BTreeMap<String, f64>,
) -> Vec<(String, u32, u32)> {
    if total_count == 0 {
        return Vec::new();
    }

    let mut active_types: Vec<String> = if !requested_types.is_empty() {
        let mut dedup = Vec::new();
        for t in requested_types {
            let norm = t.trim().to_ascii_lowercase();
            if GENERATABLE_QUESTION_TYPES.contains(&norm.as_str()) && !dedup.contains(&norm) {
                dedup.push(norm);
            }
        }
        dedup
    } else {
        GENERATABLE_QUESTION_TYPES
            .iter()
            .filter(|k| weights.get(**k).copied().unwrap_or(0.0) > 0.0)
            .map(|k| (*k).to_string())
            .collect()
    };

    if active_types.is_empty() {
        active_types = vec!["single_choice".to_string(), "short_answer".to_string()];
    }

    let active_sum: f64 = active_types
        .iter()
        .map(|k| weights.get(k).copied().unwrap_or(0.0).max(0.0))
        .sum();

    let norm_weights: Vec<(String, f64)> = if active_sum > 0.0 {
        active_types
            .iter()
            .map(|k| (k.clone(), weights.get(k).copied().unwrap_or(0.0).max(0.0) / active_sum))
            .collect()
    } else {
        let eq = 1.0 / (active_types.len() as f64);
        active_types.iter().map(|k| (k.clone(), eq)).collect()
    };

    let mut quotas: Vec<(String, u32, f64, u32)> = norm_weights
        .iter()
        .map(|(k, w)| {
            let exact = (*w) * (total_count as f64);
            let floor = exact.floor() as u32;
            let rem = exact - (floor as f64);
            let pct = (w * 100.0).round() as u32;
            (k.clone(), floor, rem, pct)
        })
        .collect();

    let assigned: u32 = quotas.iter().map(|(_, f, _, _)| *f).sum();
    let mut remaining = total_count.saturating_sub(assigned);

    let mut order: Vec<usize> = (0..quotas.len()).collect();
    order.sort_by(|&a, &b| {
        quotas[b]
            .2
            .total_cmp(&quotas[a].2)
            .then_with(|| quotas[b].3.cmp(&quotas[a].3))
            .then_with(|| a.cmp(&b))
    });

    for idx in order {
        if remaining == 0 {
            break;
        }
        quotas[idx].1 += 1;
        remaining -= 1;
    }

    quotas
        .into_iter()
        .filter(|(_, cnt, _, _)| *cnt > 0)
        .map(|(k, cnt, _, pct)| (k, cnt, pct))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_subject_matrix(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    section_ids: Option<&[String]>,
    requested_profile: Option<&str>,
    custom_matrix: Option<&SubjectWeightMatrixInput>,
    requested_types: &[String],
    count: u32,
    is_zh: bool,
) -> AppResult<ResolvedSubjectMatrix> {
    let trimmed_req = requested_profile.map(str::trim).unwrap_or("auto");
    let (preset, auto_detected) = if trimmed_req.is_empty() || trimmed_req.eq_ignore_ascii_case("auto") {
        let sample = collect_scope_sample_text(conn, scope_kind, scope_id, section_ids);
        let inferred_id = infer_subject_profile_from_text(&sample);
        (find_preset(inferred_id).unwrap_or(&PRESETS[1]), true)
    } else {
        (find_preset(trimmed_req).unwrap_or(&PRESETS[1]), false)
    };

    let mut type_weights: BTreeMap<String, f64> = preset
        .type_weights
        .iter()
        .map(|(k, v)| ((*k).to_string(), *v))
        .collect();
    let mut focus_weights_map: BTreeMap<String, f64> = preset
        .focus_weights
        .iter()
        .map(|(k, v)| ((*k).to_string(), *v))
        .collect();

    if let Some(custom) = custom_matrix {
        if !custom.question_type_weights.is_empty() {
            let norm = normalize_weights(&custom.question_type_weights, &GENERATABLE_QUESTION_TYPES);
            if norm.values().sum::<f64>() > 0.0 {
                type_weights = norm;
            }
        }
        if !custom.focus_dimension_weights.is_empty() {
            let norm = normalize_weights(&custom.focus_dimension_weights, &FOCUS_DIMENSIONS);
            if norm.values().sum::<f64>() > 0.0 {
                focus_weights_map = norm;
            }
        }
    }

    let allocated = allocate_question_counts(count, requested_types, &type_weights);
    let effective_question_types: Vec<String> = allocated.iter().map(|(k, _, _)| k.clone()).collect();
    let type_allocation: Vec<TypeAllocationItem> = allocated
        .into_iter()
        .map(|(kind, cnt, pct)| TypeAllocationItem {
            label: kind_label(&kind, is_zh).to_string(),
            kind,
            count: cnt,
            weight_pct: pct,
        })
        .collect();

    let focus_weights: Vec<FocusWeightItem> = FOCUS_DIMENSIONS
        .iter()
        .filter_map(|&dim| {
            let w = focus_weights_map.get(dim).copied().unwrap_or(0.0);
            let pct = (w * 100.0).round() as u32;
            if pct == 0 {
                return None;
            }
            Some(FocusWeightItem {
                dimension: dim.to_string(),
                label: dimension_label(dim, is_zh).to_string(),
                weight_pct: pct,
            })
        })
        .collect();

    Ok(ResolvedSubjectMatrix {
        profile_id: preset.id.to_string(),
        profile_label: if is_zh { preset.label_zh } else { preset.label_en }.to_string(),
        auto_detected,
        guidance: if is_zh { preset.guidance_zh } else { preset.guidance_en }.to_string(),
        type_allocation,
        focus_weights,
        effective_question_types,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_stem_and_humanities_profiles_accurately() {
        assert_eq!(
            infer_subject_profile_from_text("第5章 离散时间信号分析 傅里叶变换 FFT 定理证明 旋转因子"),
            "stem_math"
        );
        assert_eq!(
            infer_subject_profile_from_text("中国近代史 历史文献 宪法 条约 思想史 哲学伦理"),
            "humanities"
        );
        assert_eq!(
            infer_subject_profile_from_text("宏观经济学 货币政策 财政政策 通货膨胀 供给需求弹性"),
            "social_science"
        );
    }

    #[test]
    fn allocates_exact_question_counts_by_subject_weight_matrix() {
        let stem_weights: BTreeMap<String, f64> = PRESETS[0]
            .type_weights
            .iter()
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect();
        let alloc_stem = allocate_question_counts(10, &[], &stem_weights);
        let total: u32 = alloc_stem.iter().map(|(_, c, _)| *c).sum();
        assert_eq!(total, 10);
        assert!(alloc_stem.iter().any(|(k, c, _)| k == "calculation" && *c >= 3));
        assert!(alloc_stem.iter().any(|(k, c, _)| k == "proof" && *c >= 2));

        let hum_weights: BTreeMap<String, f64> = PRESETS[2]
            .type_weights
            .iter()
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect();
        let alloc_hum = allocate_question_counts(10, &[], &hum_weights);
        assert_eq!(alloc_hum.iter().map(|(_, c, _)| *c).sum::<u32>(), 10);
        assert!(!alloc_hum.iter().any(|(k, _, _)| k == "calculation" || k == "proof"));
        assert!(alloc_hum.iter().any(|(k, c, _)| k == "short_answer" && *c >= 4));
    }

    #[test]
    fn english_keyword_word_boundaries_prevent_substring_false_positives_and_filter_sections() {
        use rusqlite::params;
        use crate::db::{now_millis, open_memory};
        use crate::materials::course_create;

        // "flaw" must NOT match "law" (humanities); "general"/"generate"/"excellent" must NOT match "gene"/"cell" (medicine_bio)
        assert_eq!(
            infer_subject_profile_from_text(
                "Spot the flaw in this general generator architecture with excellent cancellation"
            ),
            "stem_engineering"
        );
        // Genuine word-bounded English keywords (including plurals) match accurately
        assert_eq!(
            infer_subject_profile_from_text("Constitutional laws, statutes, treaties, and ethics"),
            "humanities"
        );
        assert_eq!(
            infer_subject_profile_from_text("Cellular proteins, genes, clinical pathology, and immune metabolism"),
            "medicine_bio"
        );

        // collect_scope_sample_text filters chunks and titles to requested section_ids
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Interdisciplinary Reader", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_inter', ?1, 'pdf', 'Anthology', 'anth.pdf', 'sha-inter', 20, 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_hist', 'm_inter', NULL, 0, 1, 'Dynasty History and Treaties', 1, 10),
                    ('sec_math', 'm_inter', NULL, 1, 1, 'Eigenvalues and Fourier Calculus', 11, 20)",
            [],
        )
        .unwrap();
        for idx in 0..6 {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                 VALUES (?1, 'sec_hist', 'm_inter', ?2, 'Ancient history constitution statute philosophy literature treaty.', 1, 2, 10)",
                params![format!("c_hist_{idx}"), idx as i64],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('c_math_0', 'sec_math', 'm_inter', 6, 'Prove the eigenvalue theorem using matrix calculus, derivatives, and integrals.', 12, 12, 14)",
            [],
        )
        .unwrap();

        let sec_only = vec!["sec_math".to_string()];
        let resolved = resolve_subject_matrix(
            &conn,
            "material",
            "m_inter",
            Some(&sec_only),
            Some("auto"),
            None,
            &[],
            6,
            false,
        )
        .unwrap();
        assert_eq!(resolved.profile_id, "stem_math");
    }
}
