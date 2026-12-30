use chrono::{DateTime, Local, Timelike};
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::error::AppResult;
use crate::learning::mastery::tier_for_score;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyFocus {
    pub course_id: String,
    pub subject: String,
    pub material_id: Option<String>,
    pub kp_id: Option<String>,
    pub kp_title: Option<String>,
    pub mistake_id: Option<String>,
    pub mistake_status: Option<String>,
    pub recent_total: i64,
    pub recent_correct: i64,
    pub practice_tier: Option<&'static str>,
    pub exam_day: Option<String>,
    pub exam_minute: Option<i64>,
    pub plan_id: Option<String>,
}

// Keep Home independent of graph generation. Bound the rows *before* joining
// questions or sorting by topic. A retry supersedes the previous response,
// and questions with no recent work supply no evidence about mastery.
const CANDIDATES: &str = "
WITH active AS MATERIALIZED (
  SELECT c.id,c.title,c.is_implicit,
         CASE WHEN sp.id IS NOT NULL THEN p.exam_day END AS exam_day,
         CASE WHEN sp.id IS NOT NULL THEN p.exam_minute END AS exam_minute,
         sp.id AS plan_id
    FROM course c
    LEFT JOIN rs_course_policy p ON p.course_id=c.id
    LEFT JOIN study_plan sp ON sp.id=p.owner_plan_id AND sp.deleted_at IS NULL
      AND p.mode='goal' AND p.exam_day>=?1
      AND (p.exam_day>?1 OR p.exam_minute IS NULL OR p.exam_minute>?2)
   WHERE c.deleted_at IS NULL AND c.is_implicit IN (0,1) AND coalesce(p.mode,'')<>'free'
), recent AS MATERIALIZED (
  SELECT a.question_id,a.created_at,a.rowid AS seq,a.is_correct,
         row_number() OVER (PARTITION BY a.question_id ORDER BY a.created_at DESC,a.rowid DESC) AS n
    FROM attempt a
   WHERE a.rowid>(SELECT coalesce(max(rowid),0)-192 FROM attempt)
     AND a.deleted_at IS NULL AND a.created_at BETWEEN ?3 AND ?4
), practice AS (
  SELECT q.course_id,k.id AS kp_id,r.is_correct,r.created_at,
         row_number() OVER (PARTITION BY k.id ORDER BY r.created_at DESC,r.seq DESC) AS n
    FROM recent r
    JOIN question q ON q.id=r.question_id AND q.deleted_at IS NULL
    JOIN active c ON c.id=q.course_id
    CROSS JOIN question_kp l ON l.question_id=q.id
    CROSS JOIN knowledge_point k ON k.id=l.kp_id AND k.course_id=q.course_id AND k.deleted_at IS NULL
   WHERE r.n=1
     AND (c.is_implicit=0 OR q.material_id=k.material_id)
     AND (q.material_id IS NULL OR EXISTS (
       SELECT 1 FROM material WHERE id=q.material_id AND course_id=q.course_id AND deleted_at IS NULL))
     AND NOT EXISTS (SELECT 1 FROM rs_retest t WHERE t.question_id=q.id AND t.status IN ('reserved','started'))
), scores AS MATERIALIZED (
  SELECT kp_id,course_id,count(*) AS total,sum(is_correct<>0) AS correct,max(created_at) AS last_at
    FROM practice WHERE n<=5 GROUP BY kp_id,course_id
), issues AS (
  SELECT c.id AS course_id,m.id,m.status,m.updated_at,coalesce(q.material_id,k.material_id) AS material_id,
         coalesce(m.kp_id,(SELECT l.kp_id FROM question_kp l WHERE l.question_id=m.question_id LIMIT 1)) AS kp_id
    FROM active c CROSS JOIN (SELECT 'open' AS kind UNION ALL SELECT 'reviewed') s
    CROSS JOIN json_each((
      SELECT json_group_array(id) FROM (
        SELECT id FROM mistake WHERE course_id=c.id AND deleted_at IS NULL AND status=s.kind
        ORDER BY updated_at DESC LIMIT 4
      )
    )) ids
    JOIN mistake m ON m.id=ids.value
    LEFT JOIN question q ON q.id=m.question_id
    LEFT JOIN knowledge_point k ON k.id=m.kp_id
   WHERE (m.question_id IS NULL OR (q.course_id=c.id AND q.deleted_at IS NULL))
     AND (q.material_id IS NULL OR EXISTS (
       SELECT 1 FROM material WHERE id=q.material_id AND course_id=c.id AND deleted_at IS NULL))
     AND NOT EXISTS (SELECT 1 FROM rs_retest t WHERE t.question_id=q.id AND t.status IN ('reserved','started'))
     AND NOT coalesce((
       SELECT a.is_correct FROM attempt a WHERE a.question_id=q.id AND a.deleted_at IS NULL
         AND a.created_at BETWEEN m.created_at AND ?4 ORDER BY a.created_at DESC,a.rowid DESC LIMIT 1
     ),0)
), options(course_id,kp_id,mistake_id,status,material_id,last_at) AS (
  SELECT course_id,kp_id,id,status,material_id,updated_at FROM issues
  UNION ALL
  SELECT course_id,kp_id,NULL,NULL,NULL,last_at FROM scores WHERE correct<total
  UNION ALL
  SELECT id,NULL,NULL,NULL,NULL,0 FROM active WHERE exam_day<=?5 AND is_implicit=0
)
SELECT c.id,CASE WHEN c.is_implicit=1 THEN doc.title ELSE c.title END,
       CASE WHEN c.is_implicit=1 THEN doc.id END,k.id,k.title,o.mistake_id,o.status,
       coalesce(s.total,0),coalesce(s.correct,0),c.exam_day,c.exam_minute,c.plan_id,o.last_at
  FROM options o
  JOIN active c ON o.course_id=c.id
  LEFT JOIN knowledge_point k ON k.id=o.kp_id AND k.course_id=c.id AND k.deleted_at IS NULL
  LEFT JOIN material doc ON doc.id=coalesce(o.material_id,k.material_id)
      AND doc.course_id=c.id AND doc.deleted_at IS NULL
  LEFT JOIN scores s ON s.kp_id=k.id AND s.course_id=c.id
 WHERE (o.kp_id IS NULL OR k.id IS NOT NULL)
   AND (k.material_id IS NULL OR EXISTS (
     SELECT 1 FROM material WHERE id=k.material_id AND course_id=c.id AND deleted_at IS NULL))
   AND (c.is_implicit=0 OR doc.id IS NOT NULL)";

pub(super) fn choose(db: &Connection, now_ms: i64) -> AppResult<Option<StudyFocus>> {
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return Ok(None);
    };
    let local = now.with_timezone(&Local);
    let day = local.date_naive();
    let minute = local.num_seconds_from_midnight() / 60;
    let horizon = (day + chrono::Duration::days(7)).to_string();
    let mut stmt = db.prepare_cached(CANDIDATES)?;
    let mut rows = stmt.query(params![
        day.to_string(),
        minute,
        now_ms.saturating_sub(30 * 86_400_000),
        now_ms,
        horizon,
    ])?;
    let mut best = None;
    while let Some(row) = rows.next()? {
        let total: i64 = row.get(7)?;
        let correct: i64 = row.get(8)?;
        // This is recent practice accuracy, not the graph's composite score.
        // A single exercise is useful feedback but too little to label a topic.
        let tier = (total >= 2).then(|| tier_for_score(correct as f64 / total as f64));
        let item = StudyFocus {
            course_id: row.get(0)?,
            subject: row.get(1)?,
            material_id: row.get(2)?,
            kp_id: row.get(3)?,
            kp_title: row.get(4)?,
            mistake_id: row.get(5)?,
            mistake_status: row.get(6)?,
            recent_total: total,
            recent_correct: correct,
            practice_tier: tier,
            exam_day: row.get(9)?,
            exam_minute: row.get(10)?,
            plan_id: row.get(11)?,
        };
        if item.kp_id.is_some() && item.mistake_id.is_none() && tier == Some("mastered") {
            continue;
        }
        let urgent = item.exam_day.as_ref().is_some_and(|d| d <= &horizon);
        let concrete = item.kp_id.is_some() || item.mistake_id.is_some();
        let rank = (
            urgent && concrete,
            item.mistake_id.is_some(),
            concrete,
            tier == Some("weak"),
            item.mistake_status.as_deref() == Some("open"),
            std::cmp::Reverse(item.exam_day.clone().unwrap_or_else(|| "9999-12-31".into())),
            row.get::<_, i64>(12)?,
        );
        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
            best = Some((rank, item));
        }
    }
    Ok(best.map(|(_, item)| item))
}
