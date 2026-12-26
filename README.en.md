# KnowStar

[简体中文](README.md) · [Download](https://github.com/zhaoxc857/Knowstar/releases/latest) · [Contribute](CONTRIBUTING.md)

KnowStar is a local-first desktop application for studying course materials. Work through a full course or focus on a single file.

## Study a chapter

1. Import a PDF, slide deck or notes. Highlight passages and use citations to return to the source.
2. Take a diagnostic quiz and review prerequisite topics. Generate lecture notes and ask a tutor about difficult passages.
3. Solve practice problems. Keep mistakes, try variations and apply the same ideas to unfamiliar problems.
4. Review due cards and revisit weak topics. KnowStar uses your learning history to guide future sessions.

The **Contextual AI Tutor** answers questions using the material you are reading. Choose a tutor for Socratic questioning, teach-back or misconception diagnosis.

Open the **Skills Manager** to browse 14 learning skills and nine optional community skills. Each skill includes a `SKILL.md` file with instructions. Export notes as Markdown, PDF or Word and take flashcards to Anki.

## Install and upgrade

Choose the Windows x64 installer (`-setup.exe`), the macOS disk image for Apple Silicon (`aarch64`) or Intel (`x64`), or the Debian/Ubuntu x64 package (`.deb`) from the [latest release](https://github.com/zhaoxc857/Knowstar/releases/latest). Check downloads against `SHA256SUMS.txt`. The Lite edition downloads bge-m3, Pandoc and Typst when needed.

**Back up before upgrading from v0.7 or earlier.** KnowStar v0.8 uses your existing data directory and keeps courses, files, study history and the legacy database schema. Research projects from older versions are hidden. There is no automatic transfer to another application. Retain your original backup and keep application data directories separate.

Files, search indexes and progress are stored locally. Requests to a cloud provider may include your question, relevant excerpts and chat history. Review the provider's data practices and pricing. Check generated explanations and grading against the source material.

## Development

Install Node.js 22 or newer, the pnpm version specified in `package.json`, stable Rust, Python 3.12, uv and the Tauri 2 prerequisites for your platform.

```sh
pnpm install --frozen-lockfile
uv sync --project sidecar --frozen
pnpm dev
```

The React UI lives in `apps/desktop/src`. The Rust core and SQLite migrations live in `apps/desktop/src-tauri`. The Python sidecar handles parsing, OCR and embeddings. Tutor definitions and skills live in `agents` and `skills`. Run `pnpm ipc:sync` and `pnpm ipc:check` after changing desktop commands. See the [contribution guide](CONTRIBUTING.md) for testing.

[AGPL-3.0-only](LICENSE) · [Third-party components](LICENSE-THIRD-PARTY.md) · [Community skill notices](skills/community/THIRD_PARTY_NOTICES.md)
