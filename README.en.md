<div align="center">

# ⭐ KnowStar

**An AI-powered, all-in-one learning & research desktop studio** · [简体中文](./README.md)

Import slides, e-books, and academic papers to generate preview, study, practice, mistake-book, and review materials—plus multi-source literature search, OA PDF ingestion, comparison matrices, literature reviews, peer-review simulation, and citation graphs.

</div>

## ✨ Key Features

- 📚 **Multi-format Import & Reader**: Supports PDF / PPTX / DOCX / EPUB / Markdown / TXT with RapidOCR scanned-page recognition, optional vision model bridge, `bge-m3` + FTS5 hybrid RAG search, and an integrated document/slide reader with page jump
- 🔬 **Research Hub**:
  - **Multi-source Search & SSRF-Safe Ingestion**: Concurrent deduplicated search across arXiv, OpenAlex, Semantic Scholar, and Crossref; SSRF-safe & DNS-pinned OA PDF ingestion; DOI / arXiv identifier import; `.bib` / `.ris` / Zotero data directory import and BibTeX / RIS / APA 7th / GB/T 7714-2015 export
  - **Deep Reading & Page Notes**: Paper Quick Card (TL;DR JSON), Keshav Three-Pass Deep Reading, and Bilingual Digest & Equation Glossary skills; reader selection actions for academic bilingual translation, formula breakdown, and page-level paper notes
  - **Multi-Paper Synthesis**: Interactive 2–12 paper Comparison Matrix (exportable to CSV / Markdown / DOCX / PDF) and thematic Literature Review with dual attribution and switchable bibliography styles
  - **Peer Review, Reproducibility & Idea Spark**: Top-venue peer review with AI Tutor rebuttal simulation, interactive persisted Reproducibility Checklist, and follow-up research Idea Spark
  - **Citation Graph**: Locally cached 1-hop / 2-hop citation & cited-by graph with year, citation-count, and edge filtering plus 1-click bookmarking and OA PDF ingestion
- 🗂️ **Flexible Workspaces**: Organize by Courses, Standalone Single-File mode, cross-course Study Plans with daily scheduling, or Research Projects
- 🧭 **Five-stage Learning Flow**:
  - **Preview**: Course guides, prerequisite readiness checks, and diagnostic quizzes
  - **Study**: Three-level lecture notes (with KaTeX math, Mermaid diagrams, and inline citations), knowledge point extraction, and checkpointed TaskRunner generation
  - **Practice**: Subject-weighted exercise generation, auto-grading + AI rubric grading with appeals, and past-exam import
  - **Mistakes**: Photo capture + OCR/vision, AI error classification, and targeted variant drills
  - **Review**: FSRS spaced-repetition flashcards, mastery knowledge graph, and cram sheets
- 💬 **Contextual AI Tutor**: RAG-grounded streaming tutor drawer and dedicated playground with persisted sessions across Course, Plan, Material, Knowledge Point, Mistake, Artifact, Paper, and Research Project scopes plus clickable page citations
- 🧩 **Skills Manager**: 12 built-in study skills, 8 built-in research skills, and 12 curated community open-source skills (including literature review & paper writing) with enable/disable toggles, custom skill editor (visual & YAML modes), and `SKILL.md` / `.ksskill` import/export
- 🤖 **Multi-model & Multi-format Export**: DeepSeek by default with OpenAI-compatible, Anthropic, and Gemini support; export to Markdown, ZIP, Pandoc DOCX, Typst PDF, Anki (`.apkg` / `.csv`), and mind maps (HTML / XMind / OPML)
- 🔒 **Local-first**: All materials, tasks, and vector indices live in local SQLite; API keys are stored in the OS keychain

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
