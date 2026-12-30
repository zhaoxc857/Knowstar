-- One private SQLite workspace. Images are sanitized PNG bytes, never paths.
CREATE TABLE local_profile (
    id INTEGER PRIMARY KEY CHECK(id=1),
    workspace_id TEXT NOT NULL UNIQUE,
    nickname TEXT NOT NULL,
    signature TEXT NOT NULL DEFAULT '',
    avatar BLOB CHECK(length(avatar)<=2097152),
    revision INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
) STRICT;
INSERT INTO local_profile(id,workspace_id,nickname,created_at,updated_at)
SELECT 1,lower(hex(randomblob(16))),'学习者',t,t FROM (SELECT CAST(unixepoch('subsec')*1000 AS INTEGER) t);

CREATE TABLE study_settings (
    id INTEGER PRIMARY KEY CHECK(id=1),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    timezone TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    idle_seconds INTEGER NOT NULL CHECK(idle_seconds BETWEEN 60 AND 900)
) STRICT;
-- The migration runner initializes the system zone within this transaction.
INSERT INTO study_settings SELECT 1,1,'UTC',created_at,300 FROM local_profile;
CREATE TABLE study_coverage (
    start_ms INTEGER PRIMARY KEY, end_ms INTEGER CHECK(end_ms>=start_ms)
) STRICT;
INSERT INTO study_coverage(start_ms) SELECT started_at FROM study_settings;

-- Snapshot course names. Removing a business object must not cascade into history.
CREATE TABLE study_session (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, generation INTEGER NOT NULL,
    course_id TEXT, course_title TEXT, material_id TEXT, entity_id TEXT,
    kind TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('active','paused','ended','interrupted')),
    started_at INTEGER NOT NULL, last_at INTEGER NOT NULL, active_at INTEGER NOT NULL,
    monotonic_ms INTEGER NOT NULL, run_id TEXT NOT NULL, policy_version INTEGER NOT NULL DEFAULT 1
) STRICT;
CREATE INDEX study_session_live ON study_session(state,kind);
CREATE TABLE study_segment (
    id TEXT PRIMARY KEY, session_id TEXT REFERENCES study_session(id),
    course_id TEXT, course_title TEXT, material_id TEXT,
    start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL CHECK(end_ms>start_ms),
    timezone TEXT NOT NULL, kind TEXT NOT NULL,
    source TEXT NOT NULL CHECK(source IN ('auto','user_reported','confirmed_focus')),
    note TEXT CHECK(length(note)<=200), revision INTEGER NOT NULL DEFAULT 1,
    deleted_at INTEGER, request_id TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX study_segments_time ON study_segment(end_ms,start_ms) WHERE deleted_at IS NULL;
CREATE INDEX study_segments_course ON study_segment(course_id,start_ms) WHERE deleted_at IS NULL;
CREATE INDEX study_segments_session ON study_segment(session_id,end_ms);
CREATE TABLE study_manual_request (
    request_id TEXT PRIMARY KEY, segment_id TEXT NOT NULL, digest TEXT NOT NULL
) STRICT;
CREATE TABLE study_event (
    id TEXT PRIMARY KEY, kind TEXT NOT NULL, entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL, occurrence_id TEXT NOT NULL,
    course_id TEXT, course_title TEXT, material_id TEXT,
    happened_at INTEGER NOT NULL,
    source TEXT NOT NULL DEFAULT 'human_activity' CHECK(source IN ('human_activity','historical_import')),
    revision INTEGER NOT NULL DEFAULT 1, deleted_at INTEGER,
    UNIQUE(kind,entity_id,occurrence_id)
) STRICT;
CREATE INDEX study_events_time ON study_event(happened_at) WHERE deleted_at IS NULL;
CREATE INDEX study_events_course ON study_event(course_id,happened_at) WHERE deleted_at IS NULL;
CREATE TABLE study_exclusion (
    start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, course_id TEXT
) STRICT;
