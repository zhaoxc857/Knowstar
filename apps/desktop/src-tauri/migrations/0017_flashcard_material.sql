-- Manual flashcards can come from a particular document without a knowledge point.
-- Leave old cards unassigned. Their source task or knowledge point can still identify a file.
ALTER TABLE flashcard ADD COLUMN material_id TEXT REFERENCES material(id) ON DELETE CASCADE;

CREATE INDEX idx_flashcard_material ON flashcard(material_id) WHERE material_id IS NOT NULL;
