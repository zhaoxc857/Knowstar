-- A source may be purged independently. Keep its identity, title and version
-- without a cascading foreign key. Reopening a trashed note offers restoration.
CREATE TABLE learning_quick_note (
    id TEXT PRIMARY KEY,
    material_id TEXT NOT NULL UNIQUE,
    material_title_snapshot TEXT NOT NULL,
    material_sha256 TEXT NOT NULL,
    course_id TEXT NOT NULL,
    course_title_snapshot TEXT NOT NULL,
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 200),
    body_markdown TEXT NOT NULL CHECK(length(body_markdown) <= 1000000),
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    deleted_at INTEGER
);
CREATE INDEX idx_quick_note_recent ON learning_quick_note(deleted_at, updated_at DESC, id);
CREATE INDEX idx_quick_note_course ON learning_quick_note(course_id, updated_at DESC);

CREATE TABLE learning_quick_note_ref (
    id TEXT PRIMARY KEY,
    note_id TEXT NOT NULL REFERENCES learning_quick_note(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK(kind IN ('page', 'quote', 'image', 'tutor')),
    source_material_id TEXT,
    source_title_snapshot TEXT,
    source_sha256 TEXT,
    page_start INTEGER CHECK(page_start >= 1),
    page_end INTEGER CHECK(page_end >= page_start),
    quote_snapshot TEXT,
    conversation_id TEXT,
    message_id TEXT,
    citations_json TEXT,
    rect_json TEXT,
    chunk_id TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_quick_note_ref_note ON learning_quick_note_ref(note_id, created_at);

-- File paths are derived only from a validated UUID under materials/quick-notes.
-- The image reference and its one PNG share the same immutable ID.
CREATE TABLE learning_quick_note_attachment (
    id TEXT PRIMARY KEY REFERENCES learning_quick_note_ref(id) ON DELETE CASCADE,
    byte_size INTEGER NOT NULL CHECK(byte_size BETWEEN 1 AND 5242880),
    sha256 TEXT NOT NULL CHECK(length(sha256) = 64)
);

ALTER TABLE tutor_message ADD COLUMN target_page INTEGER;
ALTER TABLE tutor_message ADD COLUMN finish_reason TEXT;
