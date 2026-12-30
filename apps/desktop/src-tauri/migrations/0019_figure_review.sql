-- Page anchors are optional. Never infer an old flashcard's page from its course.
CREATE TABLE flashcard_page (
  flashcard_id TEXT PRIMARY KEY REFERENCES flashcard(id) ON DELETE CASCADE,
  material_id TEXT NOT NULL,
  source_hash TEXT NOT NULL,
  page INTEGER NOT NULL CHECK (page > 0)
);
CREATE INDEX flashcard_page_lookup ON flashcard_page(material_id, source_hash, page);

-- One local image can serve many prompts. Keep the bytes in the workspace
-- snapshot, out of ordinary list queries, prompts and plain text exports.
CREATE TABLE figure_capture (
  id TEXT PRIMARY KEY,
  crop_json TEXT NOT NULL,
  png BLOB NOT NULL CHECK (length(png) BETWEEN 1 AND 5242880)
);
CREATE TABLE figure_card (
  flashcard_id TEXT PRIMARY KEY REFERENCES flashcard(id) ON DELETE CASCADE,
  capture_id TEXT NOT NULL REFERENCES figure_capture(id),
  mask_json TEXT NOT NULL,
  answer TEXT NOT NULL,
  UNIQUE(capture_id, mask_json, answer)
);
CREATE TRIGGER figure_capture_collect AFTER DELETE ON figure_card
BEGIN
  DELETE FROM figure_capture WHERE id = OLD.capture_id
    AND NOT EXISTS (SELECT 1 FROM figure_card WHERE capture_id = OLD.capture_id);
END;

-- Keep first reveal immutable across navigation and restarts. A completed
-- review advances reps, so the next recall has a new identity.
CREATE TABLE figure_attempt (
  id TEXT PRIMARY KEY,
  card_id TEXT NOT NULL REFERENCES review_card(id) ON DELETE CASCADE,
  rep INTEGER NOT NULL,
  response TEXT NOT NULL,
  outcome TEXT NOT NULL CHECK (outcome IN ('independent','assisted','ungraded')),
  created_at INTEGER NOT NULL,
  UNIQUE(card_id, rep)
);
ALTER TABLE review_log ADD COLUMN elapsed_seconds INTEGER CHECK(elapsed_seconds BETWEEN 1 AND 7200);
