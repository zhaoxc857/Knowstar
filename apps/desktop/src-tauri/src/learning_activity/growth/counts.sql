-- Parameters: selected course (NULL means all, empty means standalone),
-- previous start, current start, current end (exclusive), current UTC ms.
WITH courses AS (
    SELECT id, CASE is_implicit WHEN 0 THEN id END AS course_id,
           CASE is_implicit WHEN 0 THEN title ELSE '' END AS course_title
    FROM course
    WHERE deleted_at IS NULL AND is_implicit IN (0,1)
      AND (?1 IS NULL OR ?1=CASE is_implicit WHEN 0 THEN id ELSE '' END)
), topics AS (
    SELECT k.id,k.course_id,k.title
    FROM knowledge_point k JOIN courses c ON c.id=k.course_id
    LEFT JOIN material m ON m.id=k.material_id
    WHERE k.deleted_at IS NULL AND m.deleted_at IS NULL
), cards AS (
    SELECT rc.id,rc.course_id,coalesce(rc.kp_id,fc.kp_id) AS kp_id,rc.reps
    FROM review_card rc JOIN courses c ON c.id=rc.course_id
    LEFT JOIN flashcard fc ON fc.id=rc.flashcard_id
    LEFT JOIN knowledge_point k ON k.id=coalesce(rc.kp_id,fc.kp_id)
    LEFT JOIN material m ON m.id=k.material_id
    WHERE rc.deleted_at IS NULL AND fc.deleted_at IS NULL AND m.deleted_at IS NULL
      AND {ACTIVE_CARD_MATERIAL_SQL}
), mistakes AS (
    SELECT m.id,m.course_id,m.kp_id,m.question_id,m.created_at
    FROM mistake m JOIN courses c ON c.id=m.course_id
    LEFT JOIN question q ON q.id=m.question_id
    LEFT JOIN material qm ON qm.id=q.material_id
    LEFT JOIN knowledge_point k ON k.id=m.kp_id
    LEFT JOIN material km ON km.id=k.material_id
    WHERE m.deleted_at IS NULL AND km.deleted_at IS NULL AND qm.deleted_at IS NULL
      AND (q.id IS NULL OR q.course_id=m.course_id)
      AND NOT EXISTS (SELECT 1 FROM rs_retest r WHERE r.question_id=m.question_id AND r.status='reserved')
), facts(course,kp,kind,source_id,at,assessed) AS (
    -- Only scored attempts and recorded evidence are graded observations.
    SELECT q.course_id,qk.kp_id,'e','attempt:'||a.id,a.created_at,1
    FROM attempt a JOIN question q ON q.id=a.question_id JOIN courses c ON c.id=q.course_id
    LEFT JOIN question_kp qk ON qk.question_id=q.id
    LEFT JOIN material m ON m.id=q.material_id
    WHERE a.deleted_at IS NULL AND q.deleted_at IS NULL AND m.deleted_at IS NULL
    UNION ALL
    SELECT k.course_id,k.id,'e','evidence:'||e.id,e.created_at,1
    FROM learning_evidence e JOIN topics k ON k.id=e.kp_id
    UNION ALL
    SELECT r.course_id,r.kp_id,'r',l.id,l.reviewed_at,r.reps>0
    FROM cards r JOIN review_log l ON l.card_id=r.id
    UNION ALL
    -- Migrated cards can retain current mastery without a dated review log.
    SELECT r.course_id,r.kp_id,'card',r.id,0,1
    FROM cards r WHERE r.reps>0 AND r.kp_id IS NOT NULL
    UNION ALL
    SELECT course_id,kp_id,'m',id,created_at,0 FROM mistakes
    UNION ALL
    SELECT m.course_id,qk.kp_id,'m',m.id,m.created_at,0
    FROM mistakes m JOIN question_kp qk ON qk.question_id=m.question_id
), scoped AS (
    -- UNION deduplicates an item within each topic and again for the whole
    -- course, even if it has both a direct and a question-to-topic binding.
    SELECT course,NULL AS kp,kind,source_id,at,assessed FROM facts WHERE at<=?5
    UNION
    SELECT f.course,k.id,f.kind,f.source_id,f.at,f.assessed
    FROM facts f JOIN topics k ON k.id=f.kp AND k.course_id=f.course WHERE f.at<=?5
)
SELECT c.course_id,c.course_title,k.id,k.title,max(s.assessed),
       count(*) FILTER (WHERE s.kind='e' AND s.at>=?3 AND s.at<?4),
       count(*) FILTER (WHERE s.kind='e' AND s.at>=?2 AND s.at<?3),
       count(*) FILTER (WHERE s.kind='m' AND s.at>=?3 AND s.at<?4),
       count(*) FILTER (WHERE s.kind='m' AND s.at>=?2 AND s.at<?3),
       count(*) FILTER (WHERE s.kind='r' AND s.at>=?3 AND s.at<?4),
       count(*) FILTER (WHERE s.kind='r' AND s.at>=?2 AND s.at<?3)
FROM scoped s JOIN courses c ON c.id=s.course
LEFT JOIN topics k ON k.id=s.kp
GROUP BY c.course_id,k.id
ORDER BY c.course_id,k.id
