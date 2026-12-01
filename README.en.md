<div align="center">

# ⭐ KnowStar

**An AI-powered, full-cycle learning desktop app** · [简体中文](./README.md)

Import slides and e-books, and get preview, study, practice, mistake-book and review materials generated for you.

</div>

> [!WARNING]
> Early development (milestone M0: project skeleton). No usable release yet.

## ✨ Features (planned)

- 📚 **Multi-format import**: PDF / PPTX / DOCX / EPUB / Markdown, with OCR and image understanding
- 🧭 **Five-stage learning flow**: Preview → Study → Practice → Mistakes → Review (FSRS spaced repetition)
- 🧩 **Skills**: built-in learning skills, custom skills, and `SKILL.md` import
- 🤖 **Multi-model**: DeepSeek by default, any OpenAI-compatible endpoint supported
- 📄 **Export**: Markdown / PDF / DOCX / interactive HTML / mind maps / Anki
- 🔒 **Local-first**: data stays on your machine; API keys live in the OS keychain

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
