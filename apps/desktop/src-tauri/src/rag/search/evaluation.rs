//! Small, labelled regression set for lexical candidate retrieval only.
//! No embeddings, network, LLM judge or generated answers. Each question has
//! one relevant chunk. Both tokenizers use the same SQLite index and scorer.
use super::*;
use crate::db::open_memory;
use crate::materials::course_create;

const CHUNKS: &[(&str, &str)] = &[
    (
        "evd",
        "特征值分解 EVD 可取实对称矩阵的单位正交特征向量作为基。",
    ),
    ("svd", "奇异值分解 SVD 保留前几项即可得到矩阵的低秩近似。"),
    ("dft", "离散傅里叶变换 DFT 将有限长序列映射为一组频域系数。"),
    ("dtft", "离散时间傅里叶变换 DTFT 的频域是连续的。"),
    (
        "clt",
        "中心极限定理 CLT 描述标准化和的分布如何趋近于正态分布。",
    ),
    ("lln", "大数定律给出样本均值收敛到总体期望的条件。"),
    (
        "gd",
        "梯度下降法 gradient descent 沿负梯度方向更新参数，步长过大可能引发振荡。",
    ),
    ("entropy", "信息熵度量随机变量的不确定性。"),
    (
        "loss",
        "分类模型常用交叉熵损失函数度量真实标签与预测分布的差异。",
    ),
    ("acc", "分类模型输出的正确预测占比称为准确率。"),
    ("lecture", "复习概率论时先列出条件概率与全概率公式。"),
];

// Long questions put the subject near the end, beginning or middle. The
// short controls include English and mixed-script queries. Keep distractors
// (EVD vs SVD, DFT vs DTFT, accuracy vs loss) in the same searchable material.
const LABELS: &[(&str, &str)] = &[
    (
        "svd",
        "如果只能保留矩阵里的主要信息而又希望尽量减小误差可不可以用奇异值分解？",
    ),
    (
        "svd",
        "对于长方形的矩阵要得到低秩近似时课上用到的方法是不是奇异值分解？",
    ),
    (
        "dft",
        "我想知道为什么课本里说有限长的采样序列可以用离散傅里叶变换转到频域？",
    ),
    (
        "clt",
        "复习概率论这部分时总是容易把几个结论记混了可以解释一下中心极限定理吗？",
    ),
    (
        "dft",
        "我没听清今天最后一道习题中频域采样和时域周期延拓为什么能用离散傅里叶变换联系起来？",
    ),
    (
        "loss",
        "分类模型输出概率之后课本上用来衡量预测误差的是不是交叉熵损失函数？",
    ),
    (
        "gd",
        "梯度下降法中的学习率太大会不会导致训练过程震荡甚至无法收敛？",
    ),
    (
        "evd",
        "课程作业要求根据特征值分解判断对称矩阵的性质时应当怎样选取正交基？",
    ),
    ("gd", "gradient descent"),
    ("dft", "DFT 离散傅里叶变换"),
    ("svd", "奇异值分解"),
    ("lln", "大数定律"),
    ("clt", "中心极限定理 CLT"),
    ("entropy", "信息熵"),
    ("dtft", "DTFT"),
    ("loss", "交叉熵损失函数"),
];

fn seed(conn: &Connection) -> Vec<String> {
    let course = course_create(conn, "Applied mathematics", None).unwrap();
    let other = course_create(conn, "Other course", None).unwrap();
    for (id, course_id) in [
        ("notes", &course.id),
        ("excluded", &course.id),
        ("foreign", &other.id),
    ] {
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', ?1, ?1, ?1, 1, 'ready', 1, 1)",
            rusqlite::params![id, course_id],
        ).unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?1, 0, 1, 'Notes', 1, 1)",
            [id],
        )
        .unwrap();
        // Out-of-scope documents are exact matches for a long question.
        let excluded = [(id, LABELS[0].1)];
        let rows = if id == "notes" { CHUNKS } else { &excluded };
        for (ord, (chunk, text)) in rows.iter().enumerate() {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                 VALUES (?1, ?2, ?2, ?3, ?4, 1, 1, 12)",
                rusqlite::params![chunk, id, ord as i64, text],
            ).unwrap();
        }
    }
    let allowed = ["notes".to_owned(), "foreign".to_owned()];
    let scope =
        resolve_eligible_material_ids(conn, Some(&course.id), None, None, Some(&allowed)).unwrap();
    assert_eq!(scope, ["notes"]);
    scope
}

/// Freeze just the old expansion for unbroken long CJK runs. Preserve the
/// complete question for phrase matching and use the normal controls unchanged.
fn prefix_baseline(query: &str) -> PartitionedQuery {
    let mut terms = partition_query_terms(query);
    let clean = query.trim_matches(is_outer_punct);
    let chars: Vec<_> = clean.chars().collect();
    if chars.len() > 21 && chars.iter().copied().all(is_cjk_char) {
        terms.long_raw_lower = vec![clean.to_owned()];
        for window in chars.windows(3).step_by(2) {
            let tri: String = window.iter().collect();
            if !terms.long_raw_lower.contains(&tri) {
                terms.long_raw_lower.push(tri);
            }
            if terms.long_raw_lower.len() == 11 {
                break;
            }
        }
        terms.long_fts_terms = terms
            .long_raw_lower
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect();
    }
    terms
}

#[derive(Default)]
struct Metrics {
    top1: usize,
    hit3: usize,
    reciprocal_rank_sum: f64,
}

impl Metrics {
    fn record(&mut self, ids: &[String], label: &str) {
        if let Some(rank) = ids.iter().take(3).position(|id| id == label) {
            self.top1 += usize::from(rank == 0);
            self.hit3 += 1;
            self.reciprocal_rank_sum += 1.0 / (rank + 1) as f64;
        }
    }

    fn report(&self, name: &str) {
        let n = LABELS.len();
        println!(
            "{name}: Top-1 {}/{n}, Hit@3 {}/{n}, MRR@3 {:.4}",
            self.top1,
            self.hit3,
            self.reciprocal_rank_sum / n as f64
        );
    }
}

#[test]
fn offline_lexical_retrieval_ranking() {
    let conn = open_memory().unwrap();
    let scope = seed(&conn);
    let metas = load_scope_material_metas(&conn, &scope).unwrap();
    let mut baseline = Metrics::default();
    let mut current = Metrics::default();
    for &(label, query) in LABELS {
        assert!(CHUNKS.iter().any(|&(id, _)| id == label));
        let staged = stage_partitioned_lexical_query(
            &conn,
            query.to_owned(),
            prefix_baseline(query),
            &scope,
            &metas,
            3,
        )
        .unwrap()
        .unwrap();
        let old: Vec<_> = evaluate_staged_lexical_query(staged, 3)
            .unwrap()
            .into_iter()
            .map(|hit| hit.chunk_id)
            .collect();
        let new = lexical_search(&conn, query, &scope, 3).unwrap();
        println!("{query} -> {label}: {old:?} -> {new:?}");
        assert!(new.iter().all(|id| id != "excluded" && id != "foreign"));
        if old.first().is_some_and(|id| id == label) {
            assert_eq!(new.first(), old.first(), "{query}");
        }
        baseline.record(&old, label);
        current.record(&new, label);
    }
    baseline.report("prefix");
    current.report("distributed");
    assert!(current.hit3 > baseline.hit3);
    assert!(current.top1 > baseline.top1);
    assert!(current.reciprocal_rank_sum > baseline.reciprocal_rank_sum);
    assert_eq!(current.hit3, LABELS.len());
}

#[test]
fn cjk_trigrams_preserve_short_queries_and_bound_expansion() {
    let short = "甲乙丙丁戊己庚辛壬癸子丑寅卯辰巳午未申酉戌";
    let offsets: Vec<_> = cjk_trigram_offsets(short.chars().count()).collect();
    assert_eq!(offsets, (0..=18).step_by(2).collect::<Vec<_>>());

    let repeated = short.repeat(16);
    let tokens = expand_query_tokens(&repeated);
    assert_eq!(tokens.len(), 1 + MAX_CJK_TRIGRAMS);
    assert!(tokens.iter().any(|s| s == "甲乙丙"));
    assert!(tokens.iter().any(|s| s == "申酉戌"));
}
