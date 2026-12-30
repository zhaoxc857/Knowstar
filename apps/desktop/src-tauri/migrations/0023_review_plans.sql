-- Unmanaged legacy tasks remain untouched until explicitly accepted.
CREATE TABLE rs_course_policy (
    course_id TEXT PRIMARY KEY NOT NULL REFERENCES course(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK(mode IN ('classroom','goal','free')),
    cursor_json TEXT CHECK(cursor_json IS NULL OR (json_valid(cursor_json) AND json_type(cursor_json)='object')),
    owner_plan_id TEXT REFERENCES study_plan(id) ON DELETE SET NULL,
    goal TEXT CHECK(goal IS NULL OR goal IN ('pass','highScore','coverage')),
    exam_day TEXT CHECK(exam_day IS NULL OR (length(exam_day)=10 AND date(exam_day,'+0 days') IS exam_day)),
    version TEXT NOT NULL CHECK(length(trim(version))>0),
    updated_at INTEGER NOT NULL,
    focus_kp_ids_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(focus_kp_ids_json) AND json_type(focus_kp_ids_json)='array'),
    exam_minute INTEGER CHECK(exam_minute IS NULL OR exam_minute BETWEEN 1 AND 1440)
) STRICT;
CREATE INDEX rs_course_policy_owner ON rs_course_policy(owner_plan_id);

CREATE TABLE rs_day_budget (
    day TEXT PRIMARY KEY NOT NULL CHECK(length(day)=10 AND date(day,'+0 days') IS day),
    total_minutes INTEGER NOT NULL CHECK(total_minutes BETWEEN 0 AND 1440),
    allocations_json TEXT NOT NULL CHECK(json_valid(allocations_json) AND json_type(allocations_json)='object'),
    version TEXT NOT NULL CHECK(length(trim(version))>0),
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE rs_task_slot (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES plan_daily_task(id) ON DELETE CASCADE,
    occurrence_key TEXT NOT NULL CHECK(length(trim(occurrence_key))>0),
    minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440),
    manual INTEGER NOT NULL CHECK(manual IN (0,1)),
    start_minute INTEGER CHECK(start_minute IS NULL OR start_minute BETWEEN 0 AND 1440-minutes),
    completed_day TEXT CHECK(completed_day IS NULL OR (length(completed_day)=10 AND date(completed_day,'+0 days') IS completed_day)),
    version TEXT NOT NULL CHECK(length(trim(version))>0),
    material_id TEXT REFERENCES material(id) ON DELETE SET NULL,
    completed_day_estimated INTEGER NOT NULL DEFAULT 0 CHECK(completed_day_estimated=0 OR
        (completed_day_estimated=1 AND completed_day IS NOT NULL)),
    UNIQUE(occurrence_key,task_id)
) STRICT;
CREATE INDEX rs_slot_material ON rs_task_slot(material_id) WHERE material_id IS NOT NULL;

CREATE TABLE rs_task_link (
    occurrence_key TEXT NOT NULL,
    task_id TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('daily','sprint')),
    source_id TEXT NOT NULL CHECK(length(trim(source_id))>0),
    PRIMARY KEY(occurrence_key,task_id,origin,source_id),
    FOREIGN KEY(occurrence_key,task_id) REFERENCES rs_task_slot(occurrence_key,task_id)
      ON DELETE CASCADE ON UPDATE CASCADE
) STRICT;
CREATE INDEX rs_link_task ON rs_task_link(task_id);
