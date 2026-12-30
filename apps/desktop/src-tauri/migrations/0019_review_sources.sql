-- Each revision keeps its own physical page map, even after a re-index.
CREATE TABLE rs_bundle (
    request_id TEXT NOT NULL PRIMARY KEY,
    input_digest TEXT NOT NULL,
    course_id TEXT NOT NULL REFERENCES course(id),
    created_at INTEGER NOT NULL
);
CREATE TABLE rs_source (
    material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
    revision TEXT NOT NULL,
    parent_revision TEXT,
    source_sha TEXT NOT NULL,
    parser_version TEXT NOT NULL,
    page_count INTEGER NOT NULL CHECK(page_count >= 0),
    is_current INTEGER NOT NULL CHECK(is_current IN (0, 1)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY(material_id, revision)
);
CREATE UNIQUE INDEX rs_source_current ON rs_source(material_id) WHERE is_current = 1;

CREATE TABLE rs_page (
    material_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    page INTEGER NOT NULL CHECK(page >= 1),
    reader_page INTEGER CHECK(reader_page >= 1 AND reader_page <= page),
    state TEXT NOT NULL CHECK(state IN ('ready','partial','unreadable','hidden')),
    local_text TEXT NOT NULL,
    recognition_text TEXT,
    page_digest TEXT NOT NULL,
    chunk_ids_json TEXT NOT NULL,
    warnings_json TEXT NOT NULL,
    PRIMARY KEY(material_id, revision, page),
    FOREIGN KEY(material_id, revision) REFERENCES rs_source(material_id, revision) ON DELETE CASCADE,
    UNIQUE(material_id, revision, reader_page),
    CHECK(state <> 'hidden' OR reader_page IS NULL)
);

CREATE TABLE rs_image (
    material_id TEXT NOT NULL REFERENCES material(id) ON DELETE CASCADE,
    image_id TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    mime TEXT NOT NULL,
    byte_len INTEGER NOT NULL CHECK(byte_len >= 0),
    PRIMARY KEY(material_id, image_id)
);

-- One image can appear more than once, including on the same page.
CREATE TABLE rs_page_image (
    material_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    page INTEGER NOT NULL,
    ord INTEGER NOT NULL CHECK(ord >= 0),
    image_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('embedded','page_render')),
    PRIMARY KEY(material_id, revision, page, ord),
    FOREIGN KEY(material_id, revision, page) REFERENCES rs_page(material_id, revision, page) ON DELETE CASCADE,
    FOREIGN KEY(material_id, image_id) REFERENCES rs_image(material_id, image_id) ON DELETE CASCADE
);
CREATE INDEX rs_image_occurrence ON rs_page_image(material_id, image_id);

CREATE TABLE rs_chapter (
    material_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    id TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('local','ai','manual')),
    title TEXT NOT NULL,
    start_page INTEGER NOT NULL CHECK(start_page >= 1),
    end_page INTEGER NOT NULL CHECK(end_page >= start_page),
    ord INTEGER NOT NULL CHECK(ord >= 0),
    PRIMARY KEY(material_id, revision, id),
    FOREIGN KEY(material_id, revision) REFERENCES rs_source(material_id, revision) ON DELETE CASCADE
);
