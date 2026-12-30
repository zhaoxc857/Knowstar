use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::{RESEARCH_LIBRARY_COURSE_ID, now_millis};
use crate::error::{AppError, AppResult};

const DESIRED_RETENTION: f32 = 0.9;

/// Pure-Rust FSRS-7 default-parameter inference engine (exact numerical parity with `fsrs` 7.0.0).
mod fsrs7 {
    const S_MIN: f32 = 0.0001;
    const S_MAX: f32 = 36_500.0;
    const D_MIN: f32 = 1.0;
    const D_MAX: f32 = 10.0;
    const DR_MIN: f32 = 0.0001;
    const DR_MAX: f32 = 0.9999;
    const MIN_T: f32 = 1.0 / 86_400.0;
    const INTERVAL_NEWTON_ITERS: usize = 7;
    const BISECTION_ITERS: usize = 50;

    const W: [f32; 34] = [
        0.1104, 2.2395, 3.9221, 11.7841, 6.1686, 0.6457, 3.6807, 1.9795, 0.0, 1.3826, 0.7024,
        0.5999, 0.8146, 0.6398, 1.0, 1.3207, 0.6707, 3.8668, 0.4416, 0.0934, 1.8631, 0.6162,
        1.0869, 0.1567, 0.0801, 0.2421, 0.9464, 0.1433, 0.7145, 0.0, 0.5667, 0.3734, 0.5333,
        0.3048,
    ];

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct MemoryState {
        pub stability: f32,
        pub difficulty: f32,
        pub stability_fast: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct ItemState {
        pub memory: MemoryState,
        pub interval: f32,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct NextStates {
        pub again: ItemState,
        pub hard: ItemState,
        pub good: ItemState,
        pub easy: ItemState,
    }

    #[derive(Debug, Default, Clone, Copy)]
    pub struct Fsrs;

    fn init_difficulty(rating: usize) -> f32 {
        W[4] - (W[5] * (rating - 1) as f32).exp() + 1.0
    }

    fn next_difficulty(d: f32, rating: usize, retention: f32) -> f32 {
        let rating = rating.clamp(1, 4);
        let mut delta_d = -W[6] * (rating as f32 - 3.0);
        if rating == 1 {
            delta_d *= retention + 0.1;
        }
        let new_d = d + (10.0 - d) * delta_d / 9.0;
        (init_difficulty(4) * 0.01 + new_d * 0.99).clamp(D_MIN, D_MAX)
    }

    fn stability_for_set(
        last_s: f32,
        last_d: f32,
        retrievability: f32,
        rating: usize,
        start: usize,
    ) -> f32 {
        let rating = rating.clamp(1, 4);
        let hard_penalty = if rating == 2 { W[start + 6] } else { 1.0 };
        let easy_bonus = if rating == 4 { W[start + 7] } else { 1.0 };
        let new_s_fail = W[start + 3]
            * ((last_s + 1.0).powf(W[start + 4]) - 1.0)
            * ((1.0 - retrievability) * W[start + 5]).exp();
        let pls = last_s.min(new_s_fail);
        let sinc = (W[start] - 1.5).exp()
            * (11.0 - last_d)
            * last_s.powf(-W[start + 1])
            * (((1.0 - retrievability) * W[start + 2]).exp() - 1.0)
            * hard_penalty
            * easy_bonus
            + 1.0;
        let new_s_success = pls.max(last_s * sinc);
        if rating > 1 { new_s_success } else { pls }.clamp(S_MIN, S_MAX)
    }

    fn fast_component_recall(t: f32, s_fast: f32) -> f32 {
        let t = t.max(0.0);
        let s_fast = s_fast.clamp(S_MIN, S_MAX);
        let decay1 = -(W[23] * s_fast.powf(W[33] - 0.3)).clamp(0.01, 0.95);
        let factor1 = ((W[25].ln() / decay1).min(60.0)).exp() - 1.0;
        (1.0 + factor1 * (t / s_fast)).powf(decay1)
    }

    fn forgetting_curve(t: f32, state: MemoryState) -> f32 {
        let t = t.max(0.0);
        let s = state.stability.max(S_MIN);
        let s_fast = state.stability_fast.max(S_MIN);
        let d = state.difficulty.clamp(D_MIN, D_MAX);

        let decay1 = -(W[23] * s_fast.powf(W[33] - 0.3)).clamp(0.01, 0.95);
        let factor1 = ((W[25].ln() / decay1).min(60.0)).exp() - 1.0;
        let r1 = (1.0 + factor1 * (t / s_fast)).powf(decay1);

        let decay2 = -W[24].clamp(0.01, 0.95);
        let factor2 = W[26].powf(1.0 / decay2) - 1.0;
        let d_timescale = ((d - 5.0) * (W[32] - 0.3)).exp();
        let r2 = (1.0 + factor2 * d_timescale * (t / s)).powf(decay2);

        let weight1 = W[27] * s_fast.powf(-W[29]);
        let weight2 = W[28] * s.powf(W[30]) * ((d - 5.0) * (W[31] - 0.5)).exp();
        let retention = (weight1 * r1 + weight2 * r2) / (weight1 + weight2);
        retention.mul_add(1.0 - 2e-5, 1e-5)
    }

    fn forgetting_curve_and_derivative(t: f32, state: MemoryState) -> (f32, f32) {
        let t = t.max(0.0);
        let s = state.stability.max(S_MIN);
        let s_fast = state.stability_fast.max(S_MIN);
        let d = state.difficulty.clamp(D_MIN, D_MAX);

        let decay1 = -(W[23] * s_fast.powf(W[33] - 0.3)).clamp(0.01, 0.95);
        let factor1 = ((W[25].ln() / decay1).min(60.0)).exp() - 1.0;
        let b1 = 1.0 + factor1 * (t / s_fast);
        let r1 = b1.powf(decay1);
        let dr1_dt = decay1 * b1.powf(decay1 - 1.0) * factor1 / s_fast;

        let decay2 = -W[24].clamp(0.01, 0.95);
        let factor2 = W[26].powf(1.0 / decay2) - 1.0;
        let d_timescale = ((d - 5.0) * (W[32] - 0.3)).exp();
        let b2 = 1.0 + factor2 * d_timescale * (t / s);
        let r2 = b2.powf(decay2);
        let dr2_dt = decay2 * b2.powf(decay2 - 1.0) * factor2 * d_timescale / s;

        let weight1 = W[27] * s_fast.powf(-W[29]);
        let weight2 = W[28] * s.powf(W[30]) * ((d - 5.0) * (W[31] - 0.5)).exp();
        let weight_sum = (weight1 + weight2).max(1e-9);
        let retention = (weight1 * r1 + weight2 * r2) / weight_sum;
        let derivative = (weight1 * dr1_dt + weight2 * dr2_dt) / weight_sum;
        (
            retention.mul_add(1.0 - 2e-5, 1e-5),
            derivative * (1.0 - 2e-5),
        )
    }

    fn next_interval_bisection(state: MemoryState, desired_retention: f32) -> f32 {
        let desired_retention = desired_retention.clamp(DR_MIN, DR_MAX);
        if desired_retention >= DR_MAX {
            return 0.0;
        }
        let mut low = 0.0;
        let mut high = state.stability.max(state.stability_fast).max(1.0);
        while forgetting_curve(high, state) > desired_retention && high < S_MAX {
            high = (high * 2.0).min(S_MAX);
        }
        for _ in 0..BISECTION_ITERS {
            let mid = (low + high) * 0.5;
            if forgetting_curve(mid, state) > desired_retention {
                low = mid;
            } else {
                high = mid;
            }
        }
        ((low + high) * 0.5).clamp(0.0, S_MAX)
    }

    fn next_interval_for_state(state: MemoryState, desired_retention: f32) -> f32 {
        let desired_retention = desired_retention.clamp(DR_MIN, DR_MAX);
        if desired_retention >= DR_MAX {
            return 0.0;
        }
        let state = MemoryState {
            stability: state.stability.clamp(S_MIN, S_MAX),
            difficulty: state.difficulty.clamp(D_MIN, D_MAX),
            stability_fast: state.stability_fast.clamp(S_MIN, S_MAX),
        };
        let min_log_t = MIN_T.ln();
        let max_log_t = S_MAX.ln();
        let mut log_t = state.stability.max(state.stability_fast).max(MIN_T).ln();
        for _ in 0..INTERVAL_NEWTON_ITERS {
            log_t = log_t.clamp(min_log_t, max_log_t);
            let t = log_t.exp().clamp(MIN_T, S_MAX);
            let (retrievability, derivative) = forgetting_curve_and_derivative(t, state);
            let df_du = (derivative * t).min(-1e-12);
            let step = ((retrievability - desired_retention) / df_du).clamp(-4.0, 4.0);
            log_t -= step;
            if !log_t.is_finite() {
                return next_interval_bisection(state, desired_retention);
            }
        }
        let interval = log_t.exp().clamp(0.0, S_MAX);
        let retrievability = forgetting_curve(interval, state);
        if retrievability.is_finite() && (retrievability - desired_retention).abs() <= 1e-3 {
            interval
        } else {
            next_interval_bisection(state, desired_retention)
        }
    }

    fn step(delta_t: f32, rating: usize, state: MemoryState, is_first: bool) -> MemoryState {
        let rating = rating.clamp(1, 4);
        if is_first && state.stability == 0.0 {
            let stability = W[rating - 1].clamp(S_MIN, S_MAX);
            return MemoryState {
                stability,
                difficulty: init_difficulty(rating).clamp(D_MIN, D_MAX),
                stability_fast: (stability * 0.8).clamp(S_MIN, S_MAX),
            };
        }
        let last = MemoryState {
            stability: state.stability.clamp(S_MIN, S_MAX),
            difficulty: state.difficulty.clamp(D_MIN, D_MAX),
            stability_fast: state.stability_fast.clamp(S_MIN, S_MAX),
        };
        let delta_t = delta_t.max(0.0);
        let retrievability = forgetting_curve(delta_t, last);
        let new_s_slow =
            stability_for_set(last.stability, last.difficulty, retrievability, rating, 7);
        let r_fast = fast_component_recall(delta_t, last.stability_fast);
        let mut new_s_fast =
            stability_for_set(last.stability_fast, last.difficulty, r_fast, rating, 15);
        if rating == 1 {
            new_s_fast = new_s_fast.min(new_s_slow * 0.8);
        }
        let new_d = next_difficulty(last.difficulty, rating, retrievability);
        MemoryState {
            stability: new_s_slow,
            difficulty: new_d,
            stability_fast: new_s_fast.clamp(S_MIN, S_MAX),
        }
    }

    impl Fsrs {
        pub fn next_states_with_elapsed_days(
            &self,
            current_memory_state: Option<MemoryState>,
            desired_retention: f32,
            days_elapsed: f32,
        ) -> Result<NextStates, &'static str> {
            let (base, is_first) = match current_memory_state {
                Some(s) => (s, false),
                None => (
                    MemoryState {
                        stability: 0.0,
                        difficulty: 0.0,
                        stability_fast: 0.0,
                    },
                    true,
                ),
            };
            let eval = |rating: usize| -> Result<ItemState, &'static str> {
                let memory = step(days_elapsed, rating, base, is_first);
                if !memory.stability.is_finite()
                    || !memory.difficulty.is_finite()
                    || !memory.stability_fast.is_finite()
                {
                    return Err("invalid FSRS memory state");
                }
                let interval = next_interval_for_state(memory, desired_retention);
                Ok(ItemState { memory, interval })
            };
            Ok(NextStates {
                again: eval(1)?,
                hard: eval(2)?,
                good: eval(3)?,
                easy: eval(4)?,
            })
        }
    }
}

use fsrs7::{Fsrs as FSRS, MemoryState};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCardView {
    #[serde(default)]
    pub visual: bool,
    pub mean_seconds: Option<f64>,
    pub id: String,
    pub course_id: String,
    pub flashcard_id: Option<String>,
    pub kp_id: Option<String>,
    pub kp_title: Option<String>,
    pub front: String,
    pub back: String,
    pub tags: Vec<String>,
    pub state: String,
    pub reps: i64,
    pub lapses: i64,
    pub stability: f64,
    pub difficulty: f64,
    pub due_at: i64,
    pub last_review_at: Option<i64>,
    pub next_intervals_days: BTreeMap<u8, f64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSubmitResult {
    pub card: ReviewCardView,
    pub log_id: String,
    pub rating: i32,
    pub elapsed_days: f64,
    pub scheduled_days: f64,
    pub next_due_at: i64,
    pub state_before: String,
    pub state_after: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateFlashcardInput {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FlashcardView {
    pub id: String,
    pub visual: bool,
    pub course_id: String,
    pub kp_id: Option<String>,
    pub kp_title: Option<String>,
    pub front: String,
    pub back: String,
    pub tags: Vec<String>,
    pub source_task_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

struct RawReviewCard {
    visual: bool,
    mean_seconds: Option<f64>,
    id: String,
    course_id: String,
    flashcard_id: Option<String>,
    kp_id: Option<String>,
    kp_title: Option<String>,
    front: String,
    back: String,
    tags_json: Option<String>,
    state: String,
    reps: i64,
    lapses: i64,
    stability: f64,
    difficulty: f64,
    due_at: i64,
    last_review_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
}

fn memory_state_for_card(reps: i64, stability: f64, difficulty: f64) -> Option<MemoryState> {
    if reps <= 0 || stability <= 0.0 || difficulty <= 0.0 {
        None
    } else {
        Some(MemoryState {
            stability: stability as f32,
            difficulty: difficulty as f32,
            stability_fast: stability as f32,
        })
    }
}

fn compute_elapsed_days(last_review_at: Option<i64>, now_ms: i64) -> f64 {
    last_review_at
        .map(|prev| ((now_ms - prev).max(0) as f64) / 86_400_000.0)
        .unwrap_or(0.0)
}

fn preview_next_intervals(
    fsrs: &FSRS,
    reps: i64,
    stability: f64,
    difficulty: f64,
    last_review_at: Option<i64>,
    now_ms: i64,
) -> BTreeMap<u8, f64> {
    let mut map = BTreeMap::new();
    let prev = memory_state_for_card(reps, stability, difficulty);
    let elapsed = compute_elapsed_days(last_review_at, now_ms) as f32;
    if let Ok(next) = fsrs.next_states_with_elapsed_days(prev, DESIRED_RETENTION, elapsed) {
        map.insert(1, (next.again.interval as f64).max(0.0));
        map.insert(2, (next.hard.interval as f64).max(0.0));
        map.insert(3, (next.good.interval as f64).max(0.0));
        map.insert(4, (next.easy.interval as f64).max(0.0));
    }
    map
}

fn to_review_card_view(raw: RawReviewCard, fsrs: &FSRS, now_ms: i64) -> ReviewCardView {
    let tags: Vec<String> = raw
        .tags_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let next_intervals_days = preview_next_intervals(
        fsrs,
        raw.reps,
        raw.stability,
        raw.difficulty,
        raw.last_review_at,
        now_ms,
    );
    ReviewCardView {
        visual: raw.visual,
        mean_seconds: raw.mean_seconds,
        id: raw.id,
        course_id: raw.course_id,
        flashcard_id: raw.flashcard_id,
        kp_id: raw.kp_id,
        kp_title: raw.kp_title,
        front: raw.front,
        back: raw.back,
        tags,
        state: raw.state,
        reps: raw.reps,
        lapses: raw.lapses,
        stability: raw.stability,
        difficulty: raw.difficulty,
        due_at: raw.due_at,
        last_review_at: raw.last_review_at,
        next_intervals_days,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
    }
}

pub(crate) const ACTIVE_CARD_MATERIAL_SQL: &str = "(fc.material_id IS NULL OR EXISTS (
    SELECT 1 FROM material m
    WHERE m.id = fc.material_id AND m.course_id = c.id AND m.deleted_at IS NULL
))";

// v16 cards may have no direct file link. A task's source file takes
// precedence over a shared topic, including when the topic was later removed.
const CARD_SOURCE_MATERIAL_SQL: &str = "CASE
    WHEN fc.material_id IS NOT NULL THEN fc.material_id
    WHEN src.scope_kind = 'material' THEN src.scope_id
    WHEN src.scope_kind = 'section' THEN (SELECT material_id FROM section WHERE id = src.scope_id)
    ELSE kp_raw.material_id
END";

// A material route is valid only when the card can be opened in that exact
// file's review queue. The caller joins task src via fc.source_task_id.
pub(crate) fn scoped_card_material_match_sql() -> String {
    format!(
        "m.course_id = c.id AND m.deleted_at IS NULL
         AND (fc.id IS NULL OR fc.course_id = c.id)
         AND m.id = {CARD_SOURCE_MATERIAL_SQL}
         AND (fc.material_id IS NOT NULL OR (
             src.deleted_at IS NULL AND (
                 src.scope_kind IN ('material', 'section')
                 OR (kp_raw.deleted_at IS NULL AND kp_raw.course_id = c.id)
             )
         ))"
    )
}

/// Shared by the due queue, card count and Anki export. Explicit source beats a
/// possibly ambiguous topic. Never infer a document from its title or course.
pub(crate) fn apply_card_scope(
    course_id: Option<&str>,
    plan_id: Option<&str>,
    material_id: Option<&str>,
    clauses: &mut Vec<String>,
    bind: &mut Vec<SqlValue>,
) {
    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        bind.push(SqlValue::Text(cid.to_string()));
        clauses.push(format!("c.id = ?{}", bind.len()));
    }
    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        bind.push(SqlValue::Text(pid.to_string()));
        let idx = bind.len();
        // Keep historical assignments for plan membership. A deleted topic
        // must not turn its card into an unassigned card in every plan.
        clauses.push(format!(
            "EXISTS (
                SELECT 1 FROM study_plan sp
                LEFT JOIN task src ON src.id = fc.source_task_id
                WHERE sp.id = ?{idx} AND sp.deleted_at IS NULL
                  AND (fc.id IS NULL OR fc.course_id = c.id)
                  AND (
                      EXISTS (
                          SELECT 1 FROM plan_material pm
                          JOIN material m ON m.id = pm.material_id
                          WHERE pm.plan_id = sp.id AND m.id = {CARD_SOURCE_MATERIAL_SQL}
                            AND m.course_id = c.id AND m.deleted_at IS NULL
                      )
                      OR (
                          ({CARD_SOURCE_MATERIAL_SQL} IS NULL
                           OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = sp.id))
                          AND (sp.course_id = c.id OR EXISTS (
                              SELECT 1 FROM plan_material pm
                              JOIN material m ON m.id = pm.material_id
                              WHERE pm.plan_id = sp.id AND m.course_id = c.id AND m.deleted_at IS NULL
                          ))
                      )
                  )
            )"
        ));
    }
    let Some(mid) = material_id else {
        clauses.push(ACTIVE_CARD_MATERIAL_SQL.to_string());
        return;
    };
    bind.push(SqlValue::Text(mid.trim().to_string()));
    let idx = bind.len();
    let source_matches = scoped_card_material_match_sql();
    clauses.push(format!(
        "EXISTS (
            SELECT 1 FROM material m
            LEFT JOIN task src ON src.id = fc.source_task_id
            WHERE m.id = ?{idx} AND {source_matches}
        )"
    ));
}

const REVIEW_METADATA: &str = "EXISTS(SELECT 1 FROM figure_card v WHERE v.flashcard_id = fc.id),
    (SELECT avg(elapsed_seconds) FROM (
        SELECT elapsed_seconds FROM review_log
        WHERE card_id = rc.id AND elapsed_seconds IS NOT NULL ORDER BY reviewed_at DESC LIMIT 10
    ))";

pub fn review_due_cards(
    conn: &Connection,
    course_id: Option<&str>,
    plan_id: Option<&str>,
    limit: Option<u32>,
    include_upcoming: Option<bool>,
) -> AppResult<Vec<ReviewCardView>> {
    review_due_cards_scoped(conn, course_id, plan_id, None, limit, include_upcoming)
}

pub(crate) fn review_due_cards_scoped(
    conn: &Connection,
    course_id: Option<&str>,
    plan_id: Option<&str>,
    material_id: Option<&str>,
    limit: Option<u32>,
    include_upcoming: Option<bool>,
) -> AppResult<Vec<ReviewCardView>> {
    let now = now_millis();
    if limit == Some(0) {
        return Ok(Vec::new());
    }
    let cap = limit.unwrap_or(50).clamp(1, 1000) as i64;
    let show_all = include_upcoming.unwrap_or(false);

    let mut clauses = vec![
        "rc.deleted_at IS NULL".to_string(),
        "c.deleted_at IS NULL AND c.is_implicit <> 2".to_string(),
        "(rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)".to_string(),
        "(kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();
    apply_card_scope(course_id, plan_id, material_id, &mut clauses, &mut bind);

    if !show_all {
        bind.push(SqlValue::Integer(now));
        clauses.push(format!("rc.due_at <= ?{}", bind.len()));
    }

    bind.push(SqlValue::Integer(cap));
    let idx = bind.len();

    let sql = format!(
        "SELECT rc.id, rc.course_id, rc.flashcard_id, kp.id, kp.title,
                rc.front, rc.back, fc.tags_json, rc.state, rc.reps, rc.lapses,
                rc.stability, rc.difficulty, rc.due_at, rc.last_review_at,
                rc.created_at, rc.updated_at, {REVIEW_METADATA}
         FROM review_card rc
         JOIN course c ON c.id = rc.course_id
         LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
         LEFT JOIN knowledge_point kp ON kp.id = rc.kp_id AND kp.deleted_at IS NULL
         LEFT JOIN knowledge_point kp_raw ON kp_raw.id = COALESCE(rc.kp_id, fc.kp_id)
         LEFT JOIN material km ON km.id = kp_raw.material_id
         WHERE {}
         ORDER BY rc.due_at ASC, rc.created_at ASC
         LIMIT ?{idx}",
        clauses.join(" AND ")
    );

    let fsrs = FSRS;
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| {
        Ok(RawReviewCard {
            id: r.get(0)?,
            course_id: r.get(1)?,
            flashcard_id: r.get(2)?,
            kp_id: r.get(3)?,
            kp_title: r.get(4)?,
            front: r.get(5)?,
            back: r.get(6)?,
            tags_json: r.get(7)?,
            state: r.get(8)?,
            reps: r.get(9)?,
            lapses: r.get(10)?,
            stability: r.get(11)?,
            difficulty: r.get(12)?,
            due_at: r.get(13)?,
            last_review_at: r.get(14)?,
            created_at: r.get(15)?,
            updated_at: r.get(16)?,
            visual: r.get(17)?,
            mean_seconds: r.get(18)?,
        })
    })?;

    let mut out = Vec::new();
    for row in rows {
        out.push(to_review_card_view(row?, &fsrs, now));
    }
    Ok(out)
}

fn load_review_card_raw(conn: &Connection, card_id: &str) -> AppResult<RawReviewCard> {
    let trimmed = card_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("cardId cannot be empty"));
    }

    let row: Option<RawReviewCard> = conn
        .query_row(
            &format!(
                "SELECT rc.id, rc.course_id, rc.flashcard_id, kp.id, kp.title,
                    rc.front, rc.back, fc.tags_json, rc.state, rc.reps, rc.lapses,
                    rc.stability, rc.difficulty, rc.due_at, rc.last_review_at,
                    rc.created_at, rc.updated_at, {REVIEW_METADATA}
             FROM review_card rc
             JOIN course c ON c.id = rc.course_id
             LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
             LEFT JOIN knowledge_point kp ON kp.id = rc.kp_id AND kp.deleted_at IS NULL
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = COALESCE(rc.kp_id, fc.kp_id)
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE rc.id = ?1
               AND rc.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
               AND {ACTIVE_CARD_MATERIAL_SQL}
               AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)"
            ),
            [trimmed],
            |r| {
                Ok(RawReviewCard {
                    id: r.get(0)?,
                    course_id: r.get(1)?,
                    flashcard_id: r.get(2)?,
                    kp_id: r.get(3)?,
                    kp_title: r.get(4)?,
                    front: r.get(5)?,
                    back: r.get(6)?,
                    tags_json: r.get(7)?,
                    state: r.get(8)?,
                    reps: r.get(9)?,
                    lapses: r.get(10)?,
                    stability: r.get(11)?,
                    difficulty: r.get(12)?,
                    due_at: r.get(13)?,
                    last_review_at: r.get(14)?,
                    created_at: r.get(15)?,
                    updated_at: r.get(16)?,
                    visual: r.get(17)?,
                    mean_seconds: r.get(18)?,
                })
            },
        )
        .optional()?;

    row.ok_or_else(|| AppError::review_card_not_found(trimmed))
}

pub fn review_submit_rating(
    conn: &mut Connection,
    card_id: &str,
    rating: i32,
) -> AppResult<ReviewSubmitResult> {
    rate_card(conn, card_id, rating, None, None)
}

pub(crate) fn rate_card(
    conn: &mut Connection,
    card_id: &str,
    rating: i32,
    elapsed_seconds: Option<u32>,
    visual_attempt_id: Option<&str>,
) -> AppResult<ReviewSubmitResult> {
    if !(1..=4).contains(&rating) {
        return Err(AppError::invalid_input(format!(
            "FSRS rating must be between 1 and 4, got {rating}"
        )));
    }

    let tx = conn.transaction()?;
    let card = load_review_card_raw(&tx, card_id)?;
    if card.visual || visual_attempt_id.is_some() {
        super::visual::validate_rating(&tx, &card.id, visual_attempt_id)?;
    }
    let elapsed_seconds = elapsed_seconds.filter(|v| (1..=7200).contains(v));
    let now = now_millis();
    let elapsed_days = compute_elapsed_days(card.last_review_at, now);

    let fsrs = FSRS;
    let prev_state = memory_state_for_card(card.reps, card.stability, card.difficulty);
    let next_states = fsrs
        .next_states_with_elapsed_days(prev_state, DESIRED_RETENTION, elapsed_days as f32)
        .map_err(|e| AppError::unknown(format!("FSRS scheduling failed: {e}")))?;

    let chosen = match rating {
        1 => next_states.again,
        2 => next_states.hard,
        3 => next_states.good,
        4 => next_states.easy,
        _ => unreachable!(),
    };

    let scheduled_days = (chosen.interval as f64).max(0.0);
    let state_before = card.state.clone();
    let next_reps = card.reps + 1;
    let next_lapses = if rating == 1 && card.reps > 0 {
        card.lapses + 1
    } else {
        card.lapses
    };

    let state_after = if rating == 1 {
        if state_before == "new" {
            "learning".to_string()
        } else {
            "relearning".to_string()
        }
    } else if scheduled_days >= 1.0 && rating >= 2 {
        "review".to_string()
    } else if state_before == "new" {
        "learning".to_string()
    } else {
        state_before.clone()
    };

    // Ensure rated cards leave the immediate due queue (min 10 min for sub-day intervals)
    let next_due_at = if scheduled_days < 1.0 {
        let delta_ms = ((scheduled_days * 86_400_000.0).round() as i64).max(600_000);
        now + delta_ms
    } else {
        let days_i64 = scheduled_days.round().max(1.0) as i64;
        now + days_i64 * 86_400_000
    };

    let next_stability = chosen.memory.stability as f64;
    let next_difficulty = chosen.memory.difficulty as f64;
    let log_id = Uuid::now_v7().to_string();

    tx.execute(
        "UPDATE review_card
         SET state = ?1,
             reps = ?2,
             lapses = ?3,
             stability = ?4,
             difficulty = ?5,
             due_at = ?6,
             last_review_at = ?7,
             updated_at = ?7
         WHERE id = ?8 AND deleted_at IS NULL",
        params![
            &state_after,
            next_reps,
            next_lapses,
            next_stability,
            next_difficulty,
            next_due_at,
            now,
            &card.id,
        ],
    )?;

    tx.execute(
        "INSERT INTO review_log (
            id, card_id, rating, elapsed_days, scheduled_days,
            state_before, state_after, reviewed_at, created_at, updated_at, elapsed_seconds
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?8, ?9)",
        params![
            &log_id,
            &card.id,
            rating,
            elapsed_days,
            scheduled_days,
            &state_before,
            &state_after,
            now,
            elapsed_seconds,
        ],
    )?;
    crate::learning_activity::events::rating(&tx, &log_id);
    tx.commit()?;

    let updated_raw = load_review_card_raw(conn, &card.id)?;
    let updated_view = to_review_card_view(updated_raw, &fsrs, now);

    Ok(ReviewSubmitResult {
        card: updated_view,
        log_id,
        rating,
        elapsed_days,
        scheduled_days,
        next_due_at,
        state_before,
        state_after,
    })
}

pub fn flashcards_list(
    conn: &Connection,
    course_id: Option<&str>,
    plan_id: Option<&str>,
) -> AppResult<Vec<FlashcardView>> {
    flashcards_list_scoped(conn, course_id, plan_id, None)
}

pub(crate) fn flashcards_list_scoped(
    conn: &Connection,
    course_id: Option<&str>,
    plan_id: Option<&str>,
    material_id: Option<&str>,
) -> AppResult<Vec<FlashcardView>> {
    let mut clauses = vec![
        "fc.deleted_at IS NULL".to_string(),
        "c.deleted_at IS NULL AND c.is_implicit <> 2".to_string(),
        "(kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();
    apply_card_scope(course_id, plan_id, material_id, &mut clauses, &mut bind);

    let sql = format!(
        "SELECT fc.id, fc.course_id, kp.id, kp.title, fc.front, fc.back,
                fc.tags_json, fc.source_task_id, fc.created_at, fc.updated_at,
                EXISTS (SELECT 1 FROM figure_card vc WHERE vc.flashcard_id = fc.id)
         FROM flashcard fc
         JOIN course c ON c.id = fc.course_id
         LEFT JOIN knowledge_point kp ON kp.id = fc.kp_id AND kp.deleted_at IS NULL
         LEFT JOIN knowledge_point kp_raw ON kp_raw.id = fc.kp_id
         LEFT JOIN material km ON km.id = kp_raw.material_id
         WHERE {}
         ORDER BY fc.created_at DESC, fc.id DESC",
        clauses.join(" AND ")
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| {
        let tags_json: String = r.get(6)?;
        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
        Ok(FlashcardView {
            id: r.get(0)?,
            course_id: r.get(1)?,
            kp_id: r.get(2)?,
            kp_title: r.get(3)?,
            front: r.get(4)?,
            back: r.get(5)?,
            tags,
            source_task_id: r.get(7)?,
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
            visual: r.get(10)?,
        })
    })?;

    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn resolve_course_id_for_flashcard(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    kp_id: Option<&str>,
) -> AppResult<String> {
    let course_id = course_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(cid) = course_id
        && material_id.is_none()
    {
        if cid == RESEARCH_LIBRARY_COURSE_ID {
            return Err(AppError::invalid_input(
                "Select a study course to create flashcards",
            ));
        }
        let implicit_flag: Option<i64> = conn
            .query_row(
                "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        match implicit_flag {
            None => return Err(AppError::course_not_found(cid)),
            Some(2) => {
                return Err(AppError::invalid_input(
                    "Select a study course to create flashcards",
                ));
            }
            Some(_) => return Ok(cid.to_string()),
        }
    }

    if let Some(mid) = material_id {
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT m.course_id, c.is_implicit
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                [mid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        return match row {
            None => Err(AppError::material_not_found(mid)),
            Some((cid, _)) if course_id.is_some_and(|requested| requested != cid) => Err(
                AppError::invalid_input("Material does not belong to the selected course"),
            ),
            Some((cid, is_implicit)) if is_implicit == 2 || cid == RESEARCH_LIBRARY_COURSE_ID => {
                Err(AppError::invalid_input(
                    "Select a study course to create flashcards from this file",
                ))
            }
            Some((cid, _)) => Ok(cid),
        };
    }

    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        let plan_row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT sp.course_id, c.is_implicit
                 FROM study_plan sp
                 LEFT JOIN course c ON c.id = sp.course_id
                 WHERE sp.id = ?1
                   AND sp.deleted_at IS NULL
                   AND (sp.course_id IS NULL OR c.deleted_at IS NULL)",
                [pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((direct_cid, direct_implicit)) = plan_row else {
            return Err(AppError::plan_not_found(pid));
        };
        if let Some(cid) = direct_cid {
            if cid == RESEARCH_LIBRARY_COURSE_ID || direct_implicit == Some(2) {
                return Err(AppError::invalid_input(
                    "Select a study course to create flashcards",
                ));
            }
            return Ok(cid);
        }
        let pm_row: Option<(String, i64)> = conn
            .query_row(
                "SELECT m.course_id, c.is_implicit
                 FROM plan_material pm
                 JOIN material m ON m.id = pm.material_id
                 JOIN course c ON c.id = m.course_id
                 WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
                 ORDER BY CASE WHEN c.is_implicit = 2 OR m.course_id = ?2 THEN 1 ELSE 0 END ASC, pm.ord ASC
                 LIMIT 1",
                params![pid, RESEARCH_LIBRARY_COURSE_ID],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((cid, is_implicit)) = pm_row {
            if cid == RESEARCH_LIBRARY_COURSE_ID || is_implicit == 2 {
                return Err(AppError::invalid_input(
                    "Select a study course to create flashcards",
                ));
            }
            return Ok(cid);
        }
        return Err(AppError::invalid_input(format!(
            "Study plan '{pid}' has no associated course"
        )));
    }

    if let Some(kid) = kp_id.map(str::trim).filter(|s| !s.is_empty()) {
        let kp_row: Option<(String, i64)> = conn
            .query_row(
                "SELECT kp.course_id, c.is_implicit
                 FROM knowledge_point kp
                 JOIN course c ON c.id = kp.course_id
                 LEFT JOIN material m ON m.id = kp.material_id
                 WHERE kp.id = ?1
                   AND kp.deleted_at IS NULL
                   AND c.deleted_at IS NULL
                   AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
                [kid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        return match kp_row {
            None => Err(AppError::invalid_input(format!(
                "Knowledge point not found: {kid}"
            ))),
            Some((cid, is_implicit)) if cid == RESEARCH_LIBRARY_COURSE_ID || is_implicit == 2 => {
                Err(AppError::invalid_input(
                    "Select a study course to create flashcards",
                ))
            }
            Some((cid, _)) => Ok(cid),
        };
    }

    Err(AppError::invalid_input(
        "A valid courseId, materialId, planId, or kpId is required to create a flashcard",
    ))
}

pub fn create_flashcard(
    conn: &mut Connection,
    input: CreateFlashcardInput,
) -> AppResult<FlashcardView> {
    create_flashcard_at(conn, input, None)
}

pub(crate) fn create_flashcard_at(
    conn: &mut Connection,
    input: CreateFlashcardInput,
    source: Option<super::visual::CardPageSource>,
) -> AppResult<FlashcardView> {
    let tx = conn.transaction()?;
    let (card, _) = create_flashcard_in_tx(&tx, input, source, now_millis())?;
    tx.commit()?;
    Ok(card)
}

pub(crate) fn create_flashcard_in_tx(
    tx: &rusqlite::Transaction<'_>,
    input: CreateFlashcardInput,
    source: Option<super::visual::CardPageSource>,
    now: i64,
) -> AppResult<(FlashcardView, String)> {
    let front = input.front.trim().to_string();
    let back = input.back.trim().to_string();
    if front.is_empty() {
        return Err(AppError::invalid_input("Flashcard front cannot be empty"));
    }
    if back.is_empty() {
        return Err(AppError::invalid_input("Flashcard back cannot be empty"));
    }

    let material_id = input.material_id.as_deref().map(str::trim);
    let course_id = resolve_course_id_for_flashcard(
        tx,
        input.course_id.as_deref(),
        material_id,
        input.plan_id.as_deref(),
        input.kp_id.as_deref(),
    )?;

    let (kp_id, kp_title): (Option<String>, Option<String>) = if let Some(kid) = input
        .kp_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let title: Option<String> = tx
            .query_row(
                "SELECT kp.title
                     FROM knowledge_point kp
                     JOIN course c ON c.id = kp.course_id
                     LEFT JOIN material m ON m.id = kp.material_id
                     WHERE kp.id = ?1
                       AND kp.course_id = ?2
                        AND (?3 IS NULL OR kp.material_id IS NULL OR kp.material_id = ?3)
                       AND kp.deleted_at IS NULL
                       AND c.deleted_at IS NULL AND c.is_implicit <> 2
                       AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
                params![kid, &course_id, material_id],
                |r| r.get(0),
            )
            .optional()?;
        let kp_title = title
            .ok_or_else(|| AppError::invalid_input(format!("Knowledge point not found: {kid}")))?;
        (Some(kid.to_string()), Some(kp_title))
    } else {
        (None, None)
    };

    let mut tags: Vec<String> = input
        .tags
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if tags.is_empty() {
        tags.push("manual".to_string());
    }
    let card = FlashcardView {
        id: Uuid::now_v7().to_string(),
        visual: false,
        course_id,
        kp_id,
        kp_title,
        front,
        back,
        tags,
        source_task_id: None,
        created_at: now,
        updated_at: now,
    };
    let review_id = insert_card_pair(tx, &card, material_id)?;
    if let Some(source) = source {
        super::visual::link_page(tx, &card.id, material_id.unwrap_or_default(), &source)?;
    }
    Ok((card, review_id))
}

pub(super) fn insert_card_pair(
    tx: &rusqlite::Transaction<'_>,
    card: &FlashcardView,
    material_id: Option<&str>,
) -> AppResult<String> {
    let rc_id = Uuid::now_v7().to_string();
    let tags_json = serde_json::to_string(&card.tags)?;
    let FlashcardView {
        id: fc_id,
        course_id,
        kp_id,
        front,
        back,
        created_at: now,
        ..
    } = card;
    tx.execute(
        "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, source_task_id, created_at, updated_at, material_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?7, ?8)",
        params![fc_id, course_id, kp_id, front, back, &tags_json, now, material_id],
    )?;
    tx.execute(
        "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'new', 0, 0, 0.0, 0.0, ?7, ?7, ?7)",
        params![&rc_id, course_id, fc_id, kp_id, front, back, now],
    )?;
    Ok(rc_id)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::db::open_db;
    use crate::materials::{StudyPlanInput, course_create, material_delete, plan_upsert};

    #[test]
    fn review_material_matches_task_section_or_kp_before_the_due_limit() {
        let conn = crate::db::open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO course (id, title, created_at, updated_at)
                 VALUES ('c', 'Math', 1, 1), ('other', 'Other', 1, 1);
             INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
                 VALUES ('a', 'c', 'pdf', 'Notes', 'a.pdf', 'a', 'ready', 1, 1),
                        ('b', 'c', 'pdf', 'Notes', 'b.pdf', 'b', 'ready', 1, 1);
             INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
                 VALUES ('sec', 'a', 0, 1, 'Limits', 1, 2);
             INSERT INTO knowledge_point (id, course_id, material_id, title, created_at, updated_at)
                 VALUES ('ka', 'c', 'a', 'Limit', 1, 1), ('kb', 'c', 'b', 'Limit', 1, 1);
             INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
                 VALUES ('ta', 'skill', 'material', 'a', 'completed', 1, 1),
                        ('tb', 'skill', 'material', 'b', 'completed', 1, 1),
                        ('ts', 'skill', 'section', 'sec', 'completed', 1, 1);
             INSERT INTO flashcard (id, course_id, kp_id, source_task_id, front, back, created_at, updated_at)
                 VALUES ('wrong', 'c', 'ka', 'tb', 'B', 'A', 1, 1),
                        ('b', 'c', 'kb', NULL, 'B', 'A', 2, 2),
                        ('unbound', 'c', NULL, NULL, 'Unassigned', 'A', 3, 3),
                        ('cross', 'other', 'ka', 'ta', 'Other course', 'A', 4, 4),
                        ('a', 'c', 'ka', NULL, 'KP', 'A', 5, 5),
                        ('gen', 'c', NULL, 'ta', 'Task', 'A', 6, 6),
                        ('section', 'c', NULL, 'ts', 'Section', 'A', 7, 7);
             INSERT INTO review_card (id, course_id, flashcard_id, front, back, due_at, created_at, updated_at)
                 SELECT id, course_id, id, front, back, created_at, created_at, updated_at FROM flashcard;",
        ).unwrap();
        let cards = flashcards_list_scoped(&conn, None, None, Some("a")).unwrap();
        assert_eq!(
            cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["section", "gen", "a"]
        );
        let due =
            review_due_cards_scoped(&conn, Some("c"), None, Some("a"), Some(2), None).unwrap();
        assert_eq!(
            due.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["a", "gen"]
        );
        for id in ["", "missing"] {
            assert!(
                flashcards_list_scoped(&conn, Some("c"), None, Some(id))
                    .unwrap()
                    .is_empty()
            );
        }
        conn.execute("UPDATE task SET deleted_at = 10 WHERE id = 'ta'", [])
            .unwrap();
        conn.execute(
            "UPDATE knowledge_point SET deleted_at = 10 WHERE id = 'ka'",
            [],
        )
        .unwrap();
        let due = review_due_cards_scoped(&conn, None, None, Some("a"), None, Some(true)).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, "section");
        conn.execute("UPDATE material SET deleted_at = 10 WHERE id = 'a'", [])
            .unwrap();
        assert!(
            flashcards_list_scoped(&conn, None, None, Some("a"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn review_material_manual_cards_reject_mismatches_and_follow_their_file() {
        let mut conn = crate::db::open_memory().unwrap();
        let source = course_create(&conn, "Source", None).unwrap();
        let target = course_create(&conn, "Target", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('a', ?1, 'pdf', 'Notes', 'a.pdf', 'sha_a', 'ready', 1, 1),
                    ('b', ?1, 'pdf', 'Notes', 'b.pdf', 'sha_b', 'ready', 1, 1)",
            [&source.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, created_at, updated_at)
             VALUES ('other_kp', ?1, 'b', 'Limit', 1, 1)",
            [&source.id],
        ).unwrap();
        let input = CreateFlashcardInput {
            course_id: Some(source.id.clone()),
            material_id: Some("a".into()),
            plan_id: None,
            kp_id: None,
            front: "Manual".into(),
            back: "Answer".into(),
            tags: None,
        };
        for invalid in [
            CreateFlashcardInput {
                course_id: Some(target.id.clone()),
                ..input.clone()
            },
            CreateFlashcardInput {
                kp_id: Some("other_kp".into()),
                ..input.clone()
            },
        ] {
            assert!(create_flashcard(&mut conn, invalid).is_err());
        }
        let card = create_flashcard(&mut conn, input.clone()).unwrap();
        crate::materials::material_move_to_course(&mut conn, "a", &target.id).unwrap();
        let due = review_due_cards(&conn, Some(&target.id), None, None, None).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].flashcard_id.as_ref(), Some(&card.id));
        material_delete(&mut conn, "a").unwrap();
        assert!(
            create_flashcard(
                &mut conn,
                CreateFlashcardInput {
                    course_id: Some(target.id.clone()),
                    ..input
                }
            )
            .is_err()
        );
        assert!(
            flashcards_list(&conn, Some(&target.id), None)
                .unwrap()
                .is_empty()
        );
        assert!(review_submit_rating(&mut conn, &due[0].id, 3).is_err());
    }

    #[test]
    fn review_due_cards_and_flashcards_list_exclude_soft_deleted_material() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("review_mat_del.db")).unwrap();
        let course = course_create(&conn, "Review Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_r1', ?1, 'pdf', 'R1.pdf', 'r1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_r2', ?1, 'pdf', 'R2.pdf', 'r2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_r1', ?1, 'mat_r1', 'KP R1', 'S1', ?2, ?2),
                    ('kp_r2', ?1, 'mat_r2', 'KP R2', 'S2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_r1', ?1, 'kp_r1', 'FC Deleted Mat', 'B1', '[]', ?2, ?2),
                    ('fc_r2', ?1, 'kp_r2', 'FC Active Mat', 'B2', '[]', ?2, ?2),
                    ('fc_r_null', ?1, NULL, 'FC Standalone', 'B3', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
             VALUES ('rc_r1', ?1, 'fc_r1', 'kp_r1', 'RC Deleted Mat', 'B1', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2),
                    ('rc_r2', ?1, 'fc_r2', 'kp_r2', 'RC Active Mat', 'B2', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2),
                    ('rc_r_null', ?1, 'fc_r_null', NULL, 'RC Standalone', 'B3', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2)",
            params![course.id, now - 1000],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Review Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_r1".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mat_r1").unwrap();

        let due_course = review_due_cards(&conn, Some(&course.id), None, None, Some(true)).unwrap();
        let due_course_fronts: Vec<&str> = due_course.iter().map(|c| c.front.as_str()).collect();
        assert!(!due_course_fronts.contains(&"RC Deleted Mat"));
        assert!(due_course_fronts.contains(&"RC Active Mat"));
        assert!(due_course_fronts.contains(&"RC Standalone"));

        let due_plan = review_due_cards(&conn, None, Some(&plan.id), None, Some(true)).unwrap();
        let due_plan_fronts: Vec<&str> = due_plan.iter().map(|c| c.front.as_str()).collect();
        assert!(!due_plan_fronts.contains(&"RC Deleted Mat"));
        assert!(due_plan_fronts.contains(&"RC Standalone"));

        let fc_course = flashcards_list(&conn, Some(&course.id), None).unwrap();
        let fc_course_fronts: Vec<&str> = fc_course.iter().map(|c| c.front.as_str()).collect();
        assert!(!fc_course_fronts.contains(&"FC Deleted Mat"));
        assert!(fc_course_fronts.contains(&"FC Active Mat"));
        assert!(fc_course_fronts.contains(&"FC Standalone"));

        let fc_plan = flashcards_list(&conn, None, Some(&plan.id)).unwrap();
        let fc_plan_fronts: Vec<&str> = fc_plan.iter().map(|c| c.front.as_str()).collect();
        assert!(!fc_plan_fronts.contains(&"FC Deleted Mat"));
        assert!(fc_plan_fronts.contains(&"FC Standalone"));

        let rate_err = review_submit_rating(&mut conn, "rc_r1", 3).unwrap_err();
        assert_eq!(rate_err.code, "review_card_not_found");
    }

    #[test]
    fn plan_scoped_review_and_flashcards_exclude_null_kp_on_rc_and_soft_deleted_kp_in_excluded_mat()
    {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("review_plan_excl.db")).unwrap();
        let course = course_create(&conn, "Review Plan Excl Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('rm_in', ?1, 'pdf', 'In.pdf', 'in.pdf', 'a', 'ready', ?2, ?2),
                    ('rm_ex', ?1, 'pdf', 'Ex.pdf', 'ex.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_in', ?1, 'rm_in', 'KP In', 'S1', ?2, ?2, NULL),
                    ('kp_ex_act', ?1, 'rm_ex', 'KP Ex Act', 'S2', ?2, ?2, NULL),
                    ('kp_ex_del', ?1, 'rm_ex', 'KP Ex Del', 'S3', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_in', ?1, 'kp_in', 'FC_IN', 'B1', '[]', ?2, ?2),
                    ('fc_ex_act', ?1, 'kp_ex_act', 'FC_EX_ACT', 'B2', '[]', ?2, ?2),
                    ('fc_ex_del_kp', ?1, 'kp_ex_del', 'FC_FROM_EXCLUDED_MAT_DEL_KP', 'B3', '[]', ?2, ?2),
                    ('fc_null', ?1, NULL, 'FC_STANDALONE', 'B4', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
             VALUES ('rc_in', ?1, 'fc_in', 'kp_in', 'RC_IN', 'B1', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2),
                    ('rc_m2_null_kpid', ?1, 'fc_ex_act', NULL, 'RC_M2_NULL_KPID', 'B2', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2),
                    ('rc_ex_del_kp', ?1, 'fc_ex_del_kp', 'kp_ex_del', 'RC_FROM_EXCLUDED_MAT_DEL_KP', 'B3', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2),
                    ('rc_null', ?1, 'fc_null', NULL, 'RC_STANDALONE', 'B4', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2)",
            params![course.id, now - 1000],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Include rm_in Only".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id),
                material_ids: vec!["rm_in".to_string()],
            },
        )
        .unwrap();

        let due_plan = review_due_cards(&conn, None, Some(&plan.id), None, Some(true)).unwrap();
        let due_fronts: Vec<&str> = due_plan.iter().map(|c| c.front.as_str()).collect();
        assert!(due_fronts.contains(&"RC_IN"));
        assert!(due_fronts.contains(&"RC_STANDALONE"));
        assert!(!due_fronts.contains(&"RC_M2_NULL_KPID"));
        assert!(!due_fronts.contains(&"RC_FROM_EXCLUDED_MAT_DEL_KP"));

        let fc_plan = flashcards_list(&conn, None, Some(&plan.id)).unwrap();
        let fc_fronts: Vec<&str> = fc_plan.iter().map(|c| c.front.as_str()).collect();
        assert!(fc_fronts.contains(&"FC_IN"));
        assert!(fc_fronts.contains(&"FC_STANDALONE"));
        assert!(!fc_fronts.contains(&"FC_EX_ACT"));
        assert!(!fc_fronts.contains(&"FC_FROM_EXCLUDED_MAT_DEL_KP"));
    }

    #[test]
    fn review_and_flashcards_sanitize_soft_deleted_kp_id_on_active_material() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("review_soft_kp.db")).unwrap();
        let course = course_create(&conn, "Review Soft KP Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('rm_act', ?1, 'pdf', 'Act.pdf', 'act.pdf', 'a', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_soft', ?1, 'rm_act', 'KP Soft', 'S', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_soft', ?1, 'kp_soft', 'FC_SOFT', 'B', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
             VALUES ('rc_soft', ?1, 'fc_soft', 'kp_soft', 'RC_SOFT', 'B', 'new', 0, 0, 0.0, 0.0, ?2, ?2, ?2)",
            params![course.id, now - 1000],
        )
        .unwrap();

        let due = review_due_cards(&conn, Some(&course.id), None, None, Some(true)).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].kp_id, None);
        assert_eq!(due[0].kp_title, None);

        let fcs = flashcards_list(&conn, Some(&course.id), None).unwrap();
        assert_eq!(fcs.len(), 1);
        assert_eq!(fcs[0].kp_id, None);
        assert_eq!(fcs[0].kp_title, None);

        let rated = review_submit_rating(&mut conn, "rc_soft", 3).unwrap();
        assert_eq!(rated.card.kp_id, None);
        assert_eq!(rated.card.kp_title, None);
    }

    #[test]
    fn create_flashcard_resolves_course_from_course_material_or_plan_and_creates_review_card() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("create_fc.db")).unwrap();
        let course = course_create(&conn, "Linear Algebra", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_fc1', ?1, 'pdf', 'Ch1.pdf', 'ch1.pdf', 'abc', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Exam Prep".to_string(),
                goal: None,
                deadline: None,
                course_id: None,
                material_ids: vec!["mat_fc1".to_string()],
            },
        )
        .unwrap();

        // Rejects empty front/back or missing scope
        let err_empty = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: Some(course.id.clone()),
                material_id: None,
                plan_id: None,
                kp_id: None,
                front: "   ".to_string(),
                back: "Answer".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_empty.code, "invalid_input");

        let err_no_scope = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: None,
                plan_id: None,
                kp_id: None,
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_no_scope.code, "invalid_input");

        // Resolves via material_id and via plan_id
        let fc1 = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: Some("mat_fc1".to_string()),
                plan_id: None,
                kp_id: None,
                front: "What is rank?".to_string(),
                back: "Dimension of column space.".to_string(),
                tags: Some(vec!["algebra".to_string()]),
            },
        )
        .unwrap();
        assert_eq!(fc1.course_id, course.id);
        assert_eq!(fc1.tags, vec!["algebra"]);

        let fc2 = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id.clone()),
                kp_id: None,
                front: "What is trace?".to_string(),
                back: "Sum of diagonal entries.".to_string(),
                tags: None,
            },
        )
        .unwrap();
        assert_eq!(fc2.course_id, course.id);
        assert_eq!(fc2.tags, vec!["manual"]);

        let due = review_due_cards(&conn, Some(&course.id), None, None, Some(true)).unwrap();
        assert_eq!(due.len(), 2);
        assert!(due.iter().all(|c| c.state == "new"));
    }

    #[test]
    fn create_flashcard_enforces_kp_course_match_and_infers_course_from_kp() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("create_fc_kp.db")).unwrap();
        let c1 = course_create(&conn, "Course One", None).unwrap();
        let c2 = course_create(&conn, "Course Two", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_c1', ?1, NULL, 'KP C1', 'S1', ?2, ?2)",
            params![c1.id, now],
        )
        .unwrap();

        // Cross-course kp_id must be rejected
        let cross_err = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: Some(c2.id.clone()),
                material_id: None,
                plan_id: None,
                kp_id: Some("kp_c1".to_string()),
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(cross_err.code, "invalid_input");

        // Infer course_id from kp_id when course_id/material_id/plan_id are all absent
        let fc = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: None,
                plan_id: None,
                kp_id: Some("kp_c1".to_string()),
                front: "Q2".to_string(),
                back: "A2".to_string(),
                tags: None,
            },
        )
        .unwrap();
        assert_eq!(fc.course_id, c1.id);
        assert_eq!(fc.kp_id.as_deref(), Some("kp_c1"));
        assert_eq!(fc.kp_title.as_deref(), Some("KP C1"));
    }

    #[test]
    fn create_flashcard_rejects_research_library_course_and_materials() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("create_fc_research.db")).unwrap();
        crate::db::ensure_research_library_course(&conn).unwrap();
        let study_course = course_create(&conn, "ML Study", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_paper_fc', ?1, 'pdf', 'Attention.pdf', 'attn.pdf', 'sha_fc', 'ready', ?2, ?2)",
            params![RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();

        let err_direct = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: Some(RESEARCH_LIBRARY_COURSE_ID.to_string()),
                material_id: None,
                plan_id: None,
                kp_id: None,
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_direct.code, "invalid_input");

        let err_mat = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: Some("mat_paper_fc".to_string()),
                plan_id: None,
                kp_id: None,
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_mat.code, "invalid_input");

        // Also reject creating flashcards via kp_id or plan_id pointing into __research_library__
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_res_illegal', ?1, 'mat_paper_fc', 'Illegal KP', 'S', ?2, ?2)",
            params![RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO study_plan (id, title, course_id, created_at, updated_at)
             VALUES ('plan_res_illegal', 'Illegal Plan', ?1, ?2, ?2)",
            params![RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();

        let err_kp = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: None,
                plan_id: None,
                kp_id: Some("kp_res_illegal".to_string()),
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_kp.code, "invalid_input");

        let err_plan = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: None,
                material_id: None,
                plan_id: Some("plan_res_illegal".to_string()),
                kp_id: None,
                front: "Q".to_string(),
                back: "A".to_string(),
                tags: None,
            },
        )
        .unwrap_err();
        assert_eq!(err_plan.code, "invalid_input");

        let ok = create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: Some(study_course.id.clone()),
                material_id: None,
                plan_id: None,
                kp_id: None,
                front: "Scaled dot-product".to_string(),
                back: "softmax(QK^T / sqrt(d_k))V".to_string(),
                tags: None,
            },
        )
        .unwrap();
        assert_eq!(ok.course_id, study_course.id);
    }

    #[test]
    fn pure_rust_fsrs7_matches_reference_default_weights_and_progression() {
        let fsrs = FSRS;
        let next = fsrs
            .next_states_with_elapsed_days(None, DESIRED_RETENTION, 0.0)
            .unwrap();

        // Exact golden vectors from fsrs 7.0.0 doctest (DEFAULT_PARAMETERS, DR=0.9, elapsed=0)
        assert!((next.again.memory.stability - 0.1104).abs() < 1e-6);
        assert!((next.again.memory.difficulty - 6.1686).abs() < 1e-6);
        assert!((next.again.memory.stability_fast - 0.08832).abs() < 1e-6);
        assert!((next.again.interval - 3.827_562_6e-5).abs() < 1e-7);

        assert!((next.hard.memory.stability - 2.2395).abs() < 1e-6);
        assert!((next.hard.memory.difficulty - 5.261_278).abs() < 1e-5);
        assert!((next.hard.memory.stability_fast - 1.791_600_1).abs() < 1e-5);
        assert!((next.hard.interval - 0.597_459_8).abs() < 1e-5);

        assert!((next.good.memory.stability - 3.9221).abs() < 1e-6);
        assert!((next.good.memory.difficulty - 3.530_724_3).abs() < 1e-5);
        assert!((next.good.memory.stability_fast - 3.13768).abs() < 1e-5);
        assert!((next.good.interval - 4.777_724_7).abs() < 1e-4);

        assert!((next.easy.memory.stability - 11.7841).abs() < 1e-6);
        assert!((next.easy.memory.difficulty - 1.0).abs() < 1e-6);
        assert!((next.easy.memory.stability_fast - 9.427_279).abs() < 1e-5);
        assert!((next.easy.interval - 53.869_392).abs() < 1e-4);

        // Subsequent review after 5 days with Good should strictly grow stability & interval,
        // while Again should reduce stability and raise difficulty.
        let step2 = fsrs
            .next_states_with_elapsed_days(Some(next.good.memory), DESIRED_RETENTION, 5.0)
            .unwrap();
        assert!(step2.good.memory.stability > next.good.memory.stability);
        assert!(step2.good.interval > next.good.interval);
        assert!(step2.easy.interval > step2.good.interval);
        assert!(step2.good.interval > step2.hard.interval);
        assert!(step2.again.memory.stability < next.good.memory.stability);
        assert!(step2.again.memory.difficulty > next.good.memory.difficulty);
    }
}
