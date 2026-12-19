# Third-Party Licenses & Notices

KnowStar is licensed under the **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)** (see [`LICENSE`](./LICENSE)).

This document lists third-party tools, fonts, and libraries bundled with or invoked by KnowStar, along with their licenses and source locations.

---

## 1. External Export Toolchain Binaries (Invoked as Subprocesses)

KnowStar invokes Pandoc and Typst strictly as separate CLI subprocesses over temporary files/pipes (never linked into the KnowStar executable).

### Pandoc (`3.10.1`)
- **License**: GNU General Public License v2.0 or later (`GPL-2.0-or-later`)
- **Copyright**: Copyright (C) John MacFarlane and contributors
- **Source Code & Written Offer**:
  - Upstream source: <https://github.com/jgm/pandoc> (tag `3.10.1`)
  - Written offer: In accordance with GPL-2.0 §3, anyone who receives a KnowStar distribution containing a Pandoc binary may obtain the complete corresponding source code for Pandoc from the upstream repository above or by requesting a copy via the KnowStar project repository for at least three years from distribution.
- **Usage in KnowStar**: Invoked as a standalone `pandoc` CLI process for DOCX export and Markdown-to-Typst conversion (`apps/desktop/src-tauri/src/export/`).

### Typst (`0.15.1`)
- **License**: Apache License 2.0 (`Apache-2.0`)
- **Copyright**: Copyright (C) The Typst Authors
- **Source Code**: <https://github.com/typst/typst> (tag `v0.15.1`)
- **Usage in KnowStar**: Invoked as a standalone `typst compile` CLI process for PDF typesetting (`apps/desktop/src-tauri/src/export/pdf.rs`).

---

## 2. Fonts

### Noto Sans SC / Noto Serif SC
- **License**: SIL Open Font License 1.1 (`OFL-1.1`)
- **Source**: <https://github.com/notofonts/noto-cjk>
- **Usage in KnowStar**: Primary CJK font family referenced by `knowstar.typ` and `reference.docx` (falling back to OS system CJK fonts such as `PingFang SC`, `Hiragino Sans GB`, `Microsoft YaHei`, `SimSun`, `WenQuanYi`).

---

## 3. Core Rust, Python Sidecar & Frontend Dependencies

| Component | License | Role |
|---|---|---|
| `tauri` / `tauri-build` / plugins | `MIT OR Apache-2.0` | Desktop shell, IPC, native dialogs |
| `rusqlite` (bundled SQLite) | `MIT` (SQLite: Public Domain) | Local state database |
| `sqlite-vec` | `MIT OR Apache-2.0` | Vector similarity search |
| `zip` (`9.x`) | `MIT` | Markdown + image bundle archive export |
| `tempfile` | `MIT OR Apache-2.0` | Isolated temporary export staging directories |
| `minijinja` | `Apache-2.0` | Skill prompt template rendering |
| `fsrs` (`7.x`) | `BSD-3-Clause` | FSRS spaced-repetition scheduling in Rust core |
| `reqwest` / `tokio` / `serde` | `MIT OR Apache-2.0` | Async runtime, HTTP transport, serialization |
| `PyMuPDF` (`fitz`) | `AGPL-3.0-only` | PDF parsing & slide rendering in sidecar |
| `RapidOCR` / `onnxruntime` | `Apache-2.0` / `MIT` | Local OCR in sidecar |
| `genanki` | `MIT` | Anki `.apkg` deck packaging in Python sidecar |
| `React` / `Vite` / `Tailwind CSS` | `MIT` | Frontend UI |
| `KaTeX` / `Mermaid` / `unified` | `MIT` | KnowStar Doc math, diagram & Markdown rendering |
| `pdfjs-dist` (`pdf.js`) | `Apache-2.0` | In-app PDF reader & citation highlight overlay |

---

## 4. Bundled Community Skills (12 Curated Open-Source Packs)

KnowStar bundles 12 curated, opt-in (default `enabled = false`) community `SKILL.md` prompt packs under `skills/community/` (10 `MIT` + 2 `Apache-2.0`), all verified compatible with `AGPL-3.0-only`:

- **Full Provenance, Pinned Commit SHAs, Copyright Notices & Apache-2.0 §4(b) Wrapper Notice**: see [`skills/community/THIRD_PARTY_NOTICES.md`](./skills/community/THIRD_PARTY_NOTICES.md).
- **Apache License 2.0 Full Text**: see [`skills/community/LICENSE-APACHE-2.0.txt`](./skills/community/LICENSE-APACHE-2.0.txt).
