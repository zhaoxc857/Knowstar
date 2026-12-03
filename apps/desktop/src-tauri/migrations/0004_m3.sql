-- Milestone M3 Schema: Preview, Practice, Mistakes, Review/FSRS & Daily Schedule

CREATE TABLE IF NOT EXISTS question (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
  material_id TEXT REFERENCES material(id) ON DELETE SET NULL,
  section_id TEXT REFERENCES section(id) ON DELETE SET NULL,
  source TEXT NOT NULL DEFAULT 'ai' CHECK (source IN ('diagnostic', 'ai', 'exam_import', 'variant', 'manual')),
  kind TEXT NOT NULL CHECK (kind IN ('mcq', 'tf', 'single_choice', 'multi_choice', 'fill_blank', 'short_answer', 'calculation', 'proof')),
  difficulty TEXT NOT NULL DEFAULT 'basic' CHECK (difficulty IN ('basic', 'intermediate', 'challenge')),
  stem TEXT NOT NULL,
  options_json TEXT NOT NULL DEFAULT '[]',
  answer_key TEXT NOT NULL DEFAULT '',
  rubric TEXT,
  explanation TEXT,
  tags_json TEXT NOT NULL DEFAULT '[]',
  source_task_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_question_course
  ON question(course_id, deleted_at, difficulty, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_question_material
  ON question(material_id, deleted_at);

CREATE TABLE IF NOT EXISTS question_kp (
  question_id TEXT NOT NULL REFERENCES question(id) ON DELETE CASCADE,
  kp_id TEXT NOT NULL REFERENCES knowledge_point(id) ON DELETE CASCADE,
  weight REAL NOT NULL DEFAULT 1.0,
  PRIMARY KEY (question_id, kp_id)
);

CREATE INDEX IF NOT EXISTS idx_question_kp_kp
  ON question_kp(kp_id);

CREATE TABLE IF NOT EXISTS attempt (
  id TEXT PRIMARY KEY,
  question_id TEXT NOT NULL REFERENCES question(id) ON DELETE CASCADE,
  answer_json TEXT NOT NULL,
  is_correct INTEGER NOT NULL,
  score REAL NOT NULL DEFAULT 0.0,
  max_score REAL NOT NULL DEFAULT 1.0,
  feedback TEXT NOT NULL DEFAULT '',
  grading_mode TEXT NOT NULL DEFAULT 'objective',
  rubric_breakdown_json TEXT NOT NULL DEFAULT '[]',
  mistake_id TEXT,
  original_score REAL,
  original_feedback TEXT,
  appealed INTEGER NOT NULL DEFAULT 0,
  appeal_reason TEXT,
  appealed_score REAL,
  appealed_feedback TEXT,
  appealed_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_attempt_question
  ON attempt(question_id, deleted_at, created_at DESC);

CREATE TABLE IF NOT EXISTS mistake (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
  question_id TEXT REFERENCES question(id) ON DELETE SET NULL,
  attempt_id TEXT REFERENCES attempt(id) ON DELETE SET NULL,
  kp_id TEXT REFERENCES knowledge_point(id) ON DELETE SET NULL,
  status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'reviewed', 'resolved')),
  error_type TEXT NOT NULL DEFAULT 'knowledge_gap',
  error_reason TEXT,
  diagnosis TEXT,
  source_image_path TEXT,
  stem TEXT NOT NULL DEFAULT '',
  notes TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_mistake_course
  ON mistake(course_id, deleted_at, status, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_mistake_question
  ON mistake(question_id, deleted_at);
CREATE INDEX IF NOT EXISTS idx_mistake_attempt
  ON mistake(attempt_id, deleted_at);

CREATE TABLE IF NOT EXISTS mistake_variant (
  mistake_id TEXT NOT NULL REFERENCES mistake(id) ON DELETE CASCADE,
  question_id TEXT NOT NULL REFERENCES question(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (mistake_id, question_id)
);

CREATE INDEX IF NOT EXISTS idx_mistake_variant_q
  ON mistake_variant(question_id);

CREATE TABLE IF NOT EXISTS flashcard (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
  kp_id TEXT REFERENCES knowledge_point(id) ON DELETE SET NULL,
  front TEXT NOT NULL,
  back TEXT NOT NULL,
  tags_json TEXT NOT NULL DEFAULT '[]',
  source_task_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_flashcard_course
  ON flashcard(course_id, deleted_at, created_at DESC);

CREATE TABLE IF NOT EXISTS review_card (
  id TEXT PRIMARY KEY,
  course_id TEXT NOT NULL REFERENCES course(id) ON DELETE CASCADE,
  flashcard_id TEXT REFERENCES flashcard(id) ON DELETE CASCADE,
  kp_id TEXT REFERENCES knowledge_point(id) ON DELETE SET NULL,
  front TEXT NOT NULL,
  back TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'new' CHECK (state IN ('new', 'learning', 'review', 'relearning')),
  reps INTEGER NOT NULL DEFAULT 0,
  lapses INTEGER NOT NULL DEFAULT 0,
  stability REAL NOT NULL DEFAULT 0.0,
  difficulty REAL NOT NULL DEFAULT 0.0,
  due_at INTEGER NOT NULL,
  last_review_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_review_card_due
  ON review_card(deleted_at, course_id, due_at ASC);

CREATE TABLE IF NOT EXISTS review_log (
  id TEXT PRIMARY KEY,
  card_id TEXT NOT NULL REFERENCES review_card(id) ON DELETE CASCADE,
  rating INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 4),
  elapsed_days REAL NOT NULL DEFAULT 0.0,
  scheduled_days REAL NOT NULL DEFAULT 0.0,
  state_before TEXT NOT NULL,
  state_after TEXT NOT NULL,
  reviewed_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_review_log_card
  ON review_log(card_id, reviewed_at DESC);

CREATE TABLE IF NOT EXISTS plan_daily_task (
  id TEXT PRIMARY KEY,
  plan_id TEXT NOT NULL REFERENCES study_plan(id) ON DELETE CASCADE,
  course_id TEXT REFERENCES course(id) ON DELETE SET NULL,
  kp_id TEXT REFERENCES knowledge_point(id) ON DELETE SET NULL,
  stage TEXT NOT NULL CHECK (stage IN ('preview', 'learn', 'practice', 'mistakes', 'review')),
  title TEXT NOT NULL,
  scheduled_date TEXT NOT NULL,
  ord INTEGER NOT NULL DEFAULT 0,
  completed INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_plan_daily_task_plan
  ON plan_daily_task(plan_id, deleted_at, scheduled_date ASC, ord ASC);
