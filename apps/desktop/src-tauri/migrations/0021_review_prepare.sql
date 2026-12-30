CREATE TABLE rs_prepare_quote (
    quote_id TEXT NOT NULL PRIMARY KEY,
    digest TEXT NOT NULL,
    config_digest TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('quoted', 'running', 'finished', 'expired')),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at)
);

CREATE TABLE rs_prepare_item (
    quote_id TEXT NOT NULL REFERENCES rs_prepare_quote(quote_id) ON DELETE CASCADE,
    ord INTEGER NOT NULL CHECK (ord >= 0),
    material_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    kind TEXT NOT NULL,
    page INTEGER,
    plan_json TEXT NOT NULL CHECK (json_valid(plan_json)),
    result_json TEXT CHECK (result_json IS NULL OR json_valid(result_json)),
    state TEXT NOT NULL CHECK (state IN ('pending', 'running', 'done', 'failed', 'skipped')),
    code TEXT,
    PRIMARY KEY (quote_id, ord),
    CHECK ((kind = 'outline' AND page IS NULL)
        OR (kind = 'page' AND page IS NOT NULL AND typeof(page) = 'integer' AND page BETWEEN 1 AND 2147483647)),
    FOREIGN KEY (material_id, revision) REFERENCES rs_source(material_id, revision) ON DELETE CASCADE
);

-- Page zero is unavailable to physical pages, and SQLite treats NULLs as distinct.
CREATE UNIQUE INDEX rs_prepare_one_target ON rs_prepare_item(quote_id, material_id, ifnull(page, 0));
CREATE INDEX rs_prepare_source ON rs_prepare_item(material_id, revision);
