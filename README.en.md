<div align="center">

# ⭐ KnowStar

**An AI-powered, full-cycle learning desktop app** · [简体中文](./README.md)

Import slides and e-books, and get preview, study, practice, mistake-book and review materials generated for you.

</div>

## ✨ Key Features

- 📚 **Multi-format Import & Reader**: Supports PDF / PPTX / DOCX / EPUB / Markdown / TXT with RapidOCR scanned-page recognition, optional vision model bridge, `bge-m3` + FTS5 hybrid RAG search, and an integrated document/slide reader with page jump
- 🗂️ **Flexible Workspaces**: Organize by Courses, Standalone Single-File mode, or cross-course Study Plans with automated daily scheduling
- 🧭 **Five-stage Learning Flow**:
  - **Preview**: Course guides, prerequisite readiness checks, and diagnostic quizzes
  - **Study**: Three-level lecture notes (with KaTeX math, Mermaid diagrams, and inline citations), knowledge point extraction, and checkpointed TaskRunner generation
  - **Practice**: Subject-weighted exercise generation, auto-grading + AI rubric grading with appeals, and past-exam import
  - **Mistakes**: Photo capture + OCR/vision, AI error classification, and targeted variant drills
  - **Review**: FSRS spaced-repetition flashcards, mastery knowledge graph, and cram sheets
- 💬 **Contextual AI Tutor**: RAG-grounded streaming tutor drawer and dedicated playground with persisted sessions across Course, Plan, Material, Knowledge Point, Mistake, and Artifact scopes plus clickable page citations
- 🧩 **Skills Manager**: 12 built-in skills with persistent enable/disable toggles, custom skill editor (visual & YAML modes), duplication from built-ins, and `SKILL.md` import/export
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
