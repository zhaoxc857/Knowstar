<div align="center">

# ⭐ KnowStar

**An AI-powered, all-in-one learning & research desktop studio** · [简体中文](./README.md)

Import slides, e-books, and academic papers with 7 specialized agents, a cognitive mastery engine, and an end-to-end empirical research workbench—spanning preview, study, practice, mistakes, and review through 7-provider federated search, PRISMA screening, 50-paper Map-Reduce synthesis, multi-reviewer peer review, blackboard manuscript drafting, claim-citation auditing, and CS top-venue LaTeX export.

</div>

## ✨ Key Features

- 📚 **Multi-format Import & Reader**: Supports PDF / PPTX / DOCX / EPUB / Markdown / TXT with RapidOCR scanned-page recognition, optional vision model bridge, `bge-m3` + FTS5 hybrid RAG search, and an integrated document/slide reader with page jump
- 🕵️ **7 Specialized Agents (RBAC-Enforced Cross-Provider Tool Calling + JSON-Action Fallback)**:
  - **Learning Agents (3 interactive)**: `socratic-coach` (4-tier anti-spoiler scaffolding), `feynman-examiner` (active teach-back + transfer defense), and `misconception-diagnostician` (clinical refutation + deterministic variant-pass resolution gate)
  - **Research Agents (4 background)**: `literature-scout` (federated search + citation snowballing + HITL PRISMA screening), `research-design-advisor` (Socratic RQ scoping + red-team protocol critic), `manuscript-drafter` (pre-hydrated section drafting + deterministic invariant-guarded academic polish), and `claim-citation-auditor` (zero-token Rust linters + isolated fresh-context `Reasoner` entailment check, with physically zero prose-write rights)
- 🧠 **Cognitive Mastery Engine**: Recency-, difficulty-, and prerequisite-gated mastery tracking backed by `learning_evidence`; FSRS-interleaved daily scheduler; KP-scoped interactive widgets; cross-concept `transfer-challenge` ("Spot the Flaw"); and an anti-spoiler mastery-aware AI Tutor
- 🔬 **End-to-End Empirical Research Workbench**:
  - **7 Federated Providers & SSRF-Safe Ingestion**: Concurrent deduplicated search across arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref, PubMed, and bioRxiv/medRxiv with server-side year filters; SSRF-safe & DNS-pinned OA PDF ingestion; DOI / arXiv identifier import; `.bib` / `.ris` / Zotero data directory import and BibTeX / RIS / APA 7th / GB/T 7714-2015 export
  - **6-Table SQLite Research Blackboard**: Persistent project-scoped ledger covering Research Charter, PRISMA Screening, structured Evidence Matrix, SHA-256 deterministic CSV/JSON `result_fact` registry, Sectioned Manuscript Editor, and Claim Audit
  - **50-Paper Map-Reduce Synthesis & Multi-Persona Peer Review**: Map-Reduce `compare-matrix` (interactive table exportable to CSV / Markdown / DOCX / PDF) and dual-attribution `literature-review` scaling up to 50 papers; 3-persona parallel `peer-review` + Area Chair meta-review with AI Tutor rebuttal simulation, interactive persisted Reproducibility Checklist, and Idea Spark
  - **Deep Reading, Page Notes & Citation Graph**: Paper Quick Card (TL;DR JSON), Keshav Three-Pass Deep Reading, and Bilingual Digest & Equation Glossary skills; reader selection actions for academic bilingual translation, formula breakdown, and page-level notes; locally cached 1-hop / 2-hop citation & cited-by graph with year, citation-count, and edge filtering plus 1-click bookmarking and OA PDF ingestion
- 🗂️ **Flexible Workspaces**: Organize by Courses, Standalone Single-File mode, cross-course Study Plans with FSRS-interleaved daily scheduling, or Research Projects
- 🧭 **Five-stage Learning Flow**:
  - **Preview**: Course guides, prerequisite readiness checks, and diagnostic quizzes
  - **Study**: Three-level lecture notes (with KaTeX math, Mermaid diagrams, and inline citations), knowledge point extraction, and checkpointed TaskRunner generation
  - **Practice**: Subject-weighted exercise generation, auto-grading + AI rubric grading with appeals, past-exam import, and cross-concept `transfer-challenge`
  - **Mistakes**: Photo capture + OCR/vision, AI error classification, Misconception Diagnostician sessions, and targeted variant drills
  - **Review**: FSRS spaced-repetition flashcards, mastery knowledge graph, and cram sheets
- 💬 **Contextual AI Tutor**: RAG-grounded, anti-spoiler mastery-aware streaming tutor drawer and dedicated playground with persisted sessions across Course, Plan, Material, Knowledge Point, Mistake, Artifact, Paper, and Research Project scopes plus clickable page citations
- 🧩 **Skills Manager**: 13 built-in learning skills (including `transfer-challenge`), 8 built-in research skills, and 12 curated community open-source skills (including literature review & paper writing) with enable/disable toggles, custom skill editor (visual & YAML modes), and `SKILL.md` / `.ksskill` import/export
- 🤖 **Multi-model Routing & Top-Venue Export**: DeepSeek by default with OpenAI-compatible, Anthropic, and Gemini support, plus optional `ModelRole::Fast` routing and multi-provider cost estimation; export to **CS top-venue (NeurIPS / ICLR / ACL / IEEE) LaTeX + BibTeX `.zip` bundles**, Typst PDF with bibliography rendering, Markdown, ZIP, Pandoc DOCX, Anki (`.apkg` / `.csv`), and mind maps (HTML / XMind / OPML)
- 🔒 **Local-first**: All materials, tasks, research blackboards, and vector indices live in local SQLite; API keys are stored in the OS keychain

## 🏗️ Stack

Tauri 2 · React 19 + TypeScript · Rust · SQLite · Python sidecar (parsing / OCR / embeddings)

## 🚀 Development

Prerequisites: Node.js ≥ 22, pnpm ≥ 10, Rust stable, Python 3.12 + [uv](https://docs.astral.sh/uv/).

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

See [CONTRIBUTING.md](./CONTRIBUTING.md) for details.

## 📜 License

[AGPL-3.0](./LICENSE)
