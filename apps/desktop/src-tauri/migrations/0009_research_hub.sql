-- Research Hub (R1-R5): Projects, Papers, Citations Graph & Page Notes

CREATE TABLE IF NOT EXISTS research_project (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  description TEXT,
  field TEXT,
  tags_json TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'archived', 'completed')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_research_project_active
  ON research_project(deleted_at, status, updated_at DESC);

CREATE TABLE IF NOT EXISTS paper (
  id TEXT PRIMARY KEY,
  material_id TEXT REFERENCES material(id) ON DELETE SET NULL,
  title TEXT NOT NULL,
  authors_json TEXT NOT NULL DEFAULT '[]',
  abstract_text TEXT,
  year INTEGER,
  venue TEXT,
  doi TEXT,
  arxiv_id TEXT,
  openalex_id TEXT,
  s2_id TEXT,
  url TEXT,
  pdf_url TEXT,
  is_open_access INTEGER NOT NULL DEFAULT 0,
  citation_count INTEGER NOT NULL DEFAULT 0,
  reference_count INTEGER NOT NULL DEFAULT 0,
  bibtex_raw TEXT,
  read_status TEXT NOT NULL DEFAULT 'unread' CHECK (read_status IN ('unread', 'skimming', 'reading', 'finished', 'revisit')),
  rating INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
  tags_json TEXT NOT NULL DEFAULT '[]',
  tldr_json TEXT,
  repro_checklist_json TEXT,
  source_provider TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_paper_doi_unique
  ON paper(lower(trim(doi)))
  WHERE deleted_at IS NULL AND doi IS NOT NULL AND trim(doi) != '';

CREATE UNIQUE INDEX IF NOT EXISTS idx_paper_arxiv_unique
  ON paper(lower(trim(arxiv_id)))
  WHERE deleted_at IS NULL AND arxiv_id IS NOT NULL AND trim(arxiv_id) != '';

CREATE INDEX IF NOT EXISTS idx_paper_active
  ON paper(deleted_at, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_paper_material
  ON paper(material_id, deleted_at);

CREATE INDEX IF NOT EXISTS idx_paper_read_status
  ON paper(deleted_at, read_status, year DESC);

CREATE TABLE IF NOT EXISTS research_project_paper (
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  paper_id TEXT NOT NULL REFERENCES paper(id) ON DELETE CASCADE,
  role TEXT NOT NULL DEFAULT 'related' CHECK (role IN ('core', 'baseline', 'survey', 'related')),
  added_at INTEGER NOT NULL,
  PRIMARY KEY (project_id, paper_id)
);

CREATE INDEX IF NOT EXISTS idx_rpp_paper
  ON research_project_paper(paper_id);

CREATE TABLE IF NOT EXISTS paper_citation_edge (
  id TEXT PRIMARY KEY,
  source_paper_id TEXT NOT NULL REFERENCES paper(id) ON DELETE CASCADE,
  target_paper_id TEXT REFERENCES paper(id) ON DELETE SET NULL,
  target_external_id TEXT NOT NULL,
  target_title TEXT NOT NULL,
  target_year INTEGER,
  target_authors_json TEXT NOT NULL DEFAULT '[]',
  target_doi TEXT,
  target_arxiv_id TEXT,
  target_url TEXT,
  target_pdf_url TEXT,
  target_abstract TEXT,
  target_citation_count INTEGER NOT NULL DEFAULT 0,
  edge_kind TEXT NOT NULL CHECK (edge_kind IN ('cites', 'cited_by')),
  fetched_at INTEGER NOT NULL,
  UNIQUE (source_paper_id, edge_kind, target_external_id)
);

CREATE INDEX IF NOT EXISTS idx_citation_source
  ON paper_citation_edge(source_paper_id, edge_kind);

CREATE INDEX IF NOT EXISTS idx_citation_target_paper
  ON paper_citation_edge(target_paper_id);

CREATE TABLE IF NOT EXISTS paper_note (
  id TEXT PRIMARY KEY,
  paper_id TEXT NOT NULL REFERENCES paper(id) ON DELETE CASCADE,
  page_number INTEGER NOT NULL DEFAULT 1,
  quote_text TEXT,
  content_md TEXT NOT NULL,
  note_kind TEXT NOT NULL DEFAULT 'insight' CHECK (note_kind IN ('insight', 'method', 'question', 'critique', 'equation', 'todo')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_paper_note_paper
  ON paper_note(paper_id, deleted_at, page_number ASC, created_at ASC);
