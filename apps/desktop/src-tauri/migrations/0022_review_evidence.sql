-- Existing attempts have no trustworthy history of help or disclosure.
-- Only new sessions produce evidence about independence.
CREATE TABLE rs_guide_card (
    artifact_id TEXT NOT NULL REFERENCES artifact(id) ON DELETE CASCADE,
    card_key TEXT NOT NULL,
    question_id TEXT NOT NULL REFERENCES question(id) ON DELETE CASCADE,
    fingerprint TEXT NOT NULL,
    purpose TEXT NOT NULL CHECK (purpose IN ('selfTest','retest')),
    PRIMARY KEY(artifact_id,card_key)
);
CREATE INDEX rs_card_match ON rs_guide_card(fingerprint,question_id);
CREATE INDEX rs_card_question ON rs_guide_card(question_id);

-- The artifact is provenance only. Pending submissions reserve their
-- attempt ID before an attempt row exists, including during batch grading.
CREATE TABLE rs_card_session (
    id TEXT NOT NULL PRIMARY KEY,
    question_id TEXT NOT NULL REFERENCES question(id) ON DELETE CASCADE,
    artifact_id TEXT REFERENCES artifact(id) ON DELETE SET NULL,
    card_key TEXT,
    attempt_id TEXT UNIQUE,
    answer_json TEXT CHECK (answer_json IS NULL OR json_valid(answer_json)),
    submitted_at INTEGER,
    assisted INTEGER NOT NULL CHECK (assisted IN (0,1)),
    status TEXT NOT NULL CHECK (status IN ('started','submitted','graded')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK ((status='started' AND submitted_at IS NULL AND attempt_id IS NULL AND answer_json IS NULL)
        OR (status<>'started' AND submitted_at IS NOT NULL AND attempt_id IS NOT NULL AND answer_json IS NOT NULL))
);
CREATE INDEX rs_question_sessions ON rs_card_session(question_id,created_at,id);
CREATE UNIQUE INDEX rs_one_live_session ON rs_card_session(question_id)
    WHERE status IN ('started','submitted');

CREATE TABLE rs_card_event (
    seq INTEGER PRIMARY KEY,
    event_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES rs_card_session(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    created_at INTEGER NOT NULL
);
CREATE INDEX rs_session_order ON rs_card_event(session_id,seq);

CREATE TABLE rs_grade_item (
    quote_id TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    estimate_json TEXT NOT NULL CHECK (json_valid(estimate_json)),
    state TEXT NOT NULL CHECK (state IN ('quoted','running','done','failed','skipped','expired','unknown')),
    code TEXT,
    result_json TEXT CHECK (result_json IS NULL OR json_valid(result_json)),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(quote_id,attempt_id)
);
CREATE INDEX rs_grade_attempt ON rs_grade_item(attempt_id,state);
CREATE UNIQUE INDEX rs_one_grade ON rs_grade_item(attempt_id) WHERE state='running';

CREATE TABLE rs_retest (
    id TEXT NOT NULL PRIMARY KEY,
    batch_id TEXT NOT NULL,
    course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
    kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
    question_id TEXT REFERENCES question(id) ON DELETE CASCADE,
    due_at INTEGER,
    status TEXT NOT NULL CHECK (status IN ('quoted','generating','reserved','started','done','failed','expired')),
    quote_id TEXT,
    input_digest TEXT,
    request_json TEXT CHECK (request_json IS NULL OR json_valid(request_json)),
    updated_at INTEGER NOT NULL,
    CHECK (status NOT IN ('reserved','started','done') OR question_id IS NOT NULL)
);
CREATE INDEX rs_retest_due ON rs_retest(course_id,kp_id,status,due_at);
CREATE INDEX rs_retest_batch ON rs_retest(batch_id);
CREATE INDEX rs_retest_quote ON rs_retest(quote_id);
CREATE UNIQUE INDEX rs_one_reserved ON rs_retest(question_id)
    WHERE question_id IS NOT NULL AND status IN ('reserved','started');

-- Resolve legacy evidence to an explicit question in SQLite. Consumers only
-- get the binding, never the tutor transcript or its free-form metadata.
-- NULL means a point-level record. Empty text means an unusable binding.
ALTER TABLE learning_evidence ADD COLUMN review_question_id TEXT GENERATED ALWAYS AS (
    CASE
        WHEN NOT json_valid(metadata_json) THEN
            CASE WHEN source_kind='review' THEN NULL ELSE '' END
        WHEN json_type(metadata_json)<>'object' THEN ''
        WHEN coalesce(json_type(metadata_json,'$.questionId'),'null')='null' THEN NULL
        WHEN json_type(metadata_json,'$.questionId')='text'
             AND length(trim(json_extract(metadata_json,'$.questionId')))>0
            THEN json_extract(metadata_json,'$.questionId')
        ELSE ''
    END
) VIRTUAL;
