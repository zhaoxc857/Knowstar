-- KnowStar v2 Wave 2A: 6-Table Research Workbench Blackboard Schema
-- Scoped cleanly to `research_project(id) ON DELETE CASCADE`.

-- 1. Research Charter (project-level RQ, scope, screening criteria, protocol & target venue)
CREATE TABLE IF NOT EXISTS research_charter (
  project_id TEXT PRIMARY KEY REFERENCES research_project(id) ON DELETE CASCADE,
  rq TEXT,
  sub_questions_json TEXT NOT NULL DEFAULT '[]',
  scope_in TEXT,
  scope_out TEXT,
  screening_criteria_json TEXT NOT NULL DEFAULT '{}',
  hypotheses_json TEXT NOT NULL DEFAULT '[]',
  protocol_json TEXT NOT NULL DEFAULT '{}',
  target_venue TEXT NOT NULL DEFAULT 'neurips',
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'locked')),
  updated_at INTEGER NOT NULL
);

-- 2. Research Screening (PRISMA-style candidate -> TA -> FT screening ledger)
CREATE TABLE IF NOT EXISTS research_screening (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  paper_id TEXT REFERENCES paper(id) ON DELETE SET NULL,
  external_id TEXT,
  title TEXT NOT NULL,
  authors_json TEXT NOT NULL DEFAULT '[]',
  year INTEGER,
  venue TEXT,
  query_provenance TEXT,
  stage TEXT NOT NULL DEFAULT 'candidate' CHECK (stage IN ('candidate', 'ta_in', 'ta_out', 'ft_in', 'ft_out')),
  reason TEXT,
  decided_by TEXT NOT NULL DEFAULT 'agent',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_research_screening_project
  ON research_screening(project_id, stage, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_research_screening_paper
  ON research_screening(paper_id);

-- 3. Structured Paper Evidence Matrix (per project-paper extraction)
CREATE TABLE IF NOT EXISTS paper_evidence (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  paper_id TEXT NOT NULL REFERENCES paper(id) ON DELETE CASCADE,
  problem TEXT,
  method TEXT,
  assumptions TEXT,
  datasets TEXT,
  baselines TEXT,
  metrics_json TEXT NOT NULL DEFAULT '[]',
  limitations TEXT,
  risk_of_bias TEXT,
  verified_by_human INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL,
  UNIQUE (project_id, paper_id)
);

CREATE INDEX IF NOT EXISTS idx_paper_evidence_project
  ON paper_evidence(project_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_paper_evidence_paper
  ON paper_evidence(paper_id);

-- 4. Deterministic Result Facts (anti-hallucination numeric ledger with SHA-256 provenance)
CREATE TABLE IF NOT EXISTS result_fact (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  fact_code TEXT NOT NULL,
  metric TEXT NOT NULL,
  value TEXT NOT NULL,
  uncertainty TEXT,
  unit TEXT,
  condition TEXT,
  source_file TEXT,
  locator TEXT,
  sha256 TEXT,
  status TEXT NOT NULL DEFAULT 'observed' CHECK (status IN ('observed', 'null', 'pending')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (project_id, fact_code)
);

CREATE INDEX IF NOT EXISTS idx_result_fact_project
  ON result_fact(project_id, fact_code ASC);

-- 5. Manuscript Sections (outline -> draft -> audited -> locked sections with glossary)
CREATE TABLE IF NOT EXISTS manuscript_section (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES manuscript_section(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL DEFAULT 0,
  slug TEXT NOT NULL,
  title TEXT NOT NULL,
  outline_json TEXT NOT NULL DEFAULT '[]',
  draft_md TEXT NOT NULL DEFAULT '',
  glossary_json TEXT NOT NULL DEFAULT '{}',
  version INTEGER NOT NULL DEFAULT 1,
  status TEXT NOT NULL DEFAULT 'outline' CHECK (status IN ('outline', 'draft', 'audited', 'locked')),
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_manuscript_section_project
  ON manuscript_section(project_id, ord ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_manuscript_section_slug
  ON manuscript_section(project_id, slug);

-- 6. Claim Audit Ledger (read-only auditor verdict & evidence links per claim)
CREATE TABLE IF NOT EXISTS claim_audit (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES research_project(id) ON DELETE CASCADE,
  section_id TEXT REFERENCES manuscript_section(id) ON DELETE CASCADE,
  claim_code TEXT NOT NULL,
  claim_text TEXT NOT NULL,
  claim_hash TEXT NOT NULL,
  evidence_links_json TEXT NOT NULL DEFAULT '[]',
  audit_status TEXT NOT NULL DEFAULT 'unverified' CHECK (audit_status IN ('unverified', 'supported', 'overclaimed', 'unsupported', 'contradicted')),
  auditor_note TEXT,
  review_items_json TEXT NOT NULL DEFAULT '[]',
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_claim_audit_project
  ON claim_audit(project_id, audit_status, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_claim_audit_section
  ON claim_audit(section_id, claim_code ASC);
