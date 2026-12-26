<p align="center">
  <img src="docs/brand/assets/knowstar-banner.svg" alt="KnowStar · 智星" width="100%">
</p>

<h1 align="center">KnowStar · 智星</h1>

<p align="center">
  <b>Local-First AI Cognitive Learning &amp; Full-Lifecycle Empirical Research Desktop Studio</b><br>
  <sub>5-Stage Mastery Learning · 5-Stage Blackboard Empirical Research · Dual-Track Anti-Hallucination · iOS 26 Liquid Glass</sub>
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><img src="https://img.shields.io/github/v/release/zhaoxc857/Knowstar?color=6366F1&label=Release&logo=github" alt="Latest Release"></a>
  <a href="https://github.com/zhaoxc857/Knowstar/releases"><img src="https://img.shields.io/badge/Tauri_2-Rust_Core-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2"></a>
  <a href="https://react.dev/"><img src="https://img.shields.io/badge/React_19-Liquid_Glass_UI-61DAFB?logo=react&logoColor=111827" alt="React 19"></a>
  <a href="#9-specialized-agents--dual-track-anti-hallucination"><img src="https://img.shields.io/badge/Specialized_Agents-9_RBAC-6366F1" alt="9 Specialized Agents"></a>
  <a href="#system-architecture"><img src="https://img.shields.io/badge/SQLite_Schema_v17-WAL_%2B_FTS5-003B57?logo=sqlite&logoColor=white" alt="SQLite WAL"></a>
  <a href="sidecar/pyproject.toml"><img src="https://img.shields.io/badge/Python_3.12-bge--m3_%2B_PDF-3776AB?logo=python&logoColor=white" alt="Python 3.12 Sidecar"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-34A853" alt="License: AGPL-3.0"></a>
</p>

<p align="center">
  <a href="#install--quick-start"><b>Install</b></a> ·
  <a href="#system-architecture"><b>Architecture</b></a> ·
  <a href="#9-specialized-agents--dual-track-anti-hallucination"><b>Agents</b></a> ·
  <a href="#five-stage-empirical-research-workbench"><b>Research</b></a> ·
  <a href="#cognitive-mastery--five-stage-learning-flow"><b>Learning</b></a> ·
  <a href="#performance--engineering-verification"><b>Benchmarks</b></a> ·
  <a href="CONTRIBUTING.md"><b>Develop</b></a>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <b>English</b> · <a href="README.md">中文</a>
</p>

<p align="center">
  <img src="docs/brand/assets/readme-overview.svg" alt="KnowStar Dual-Pillar Overview: Left — 5-Stage Cognitive Mastery Learning Studio (Preview, Study, Practice, Mistakes, FSRS Review, and 3 interactive learning agents); Right — 5-Stage Empirical Research Workbench (Topic & Literature, Charter, Dataset Curation, Experiments & SHA-256 Facts, Manuscript Drafting & Zero-Write-Privilege Claim Auditing, backed by 6 research agents and dual-track anti-hallucination)." width="100%">
</p>

**KnowStar (智星)** brings lecture slides, textbooks, and academic papers into one local-first desktop studio built around two deeply engineered workflows rather than a generic "chat-with-PDF" prompt box:

* **Cognitive Mastery-Driven Active Learning** — Parses multi-format course materials into hybrid `bge-m3` + FTS5 indices, tracks recency-, difficulty-, and prerequisite-gated mastery in `learning_evidence`, and guides learners across **Preview → Study → Practice → Mistakes → FSRS Review** with anti-spoiler Socratic scaffolding, Feynman teach-back defense, and clinical misconception repair.
* **5-Stage Blackboard Empirical Research** — Connects **① Topic & 7-Source Literature Search → ② Direction & Research Charter → ③ Dataset Curation & Leakage Checks → ④ Experiments & SHA-256 Result Facts → ⑤ Sectioned Manuscript Drafting & Claim-Citation Auditing** over a persistent **8-table SQLite Research Blackboard**, exporting directly to CS top-venue LaTeX + BibTeX bundles.
* **Dual-Track Anti-Hallucination Without Stifling Creativity** — Couples an **`Exploration`** track (encouraging bold ideation badged `[Hypothesis]` while scrubbing fabricated DOIs) with a **`Grounded`** track (requiring every citation to resolve in local SQLite and every empirical metric to bind to an `observed` SHA-256 `result_fact`), audited by an isolated fresh-context `claim-citation-auditor` holding **physically zero prose-write permissions**.

<table>
  <tr>
    <td align="center" width="25%"><b>9 Specialized Agents</b><br><sub>3 Learning + 6 Research<br>Hard RBAC Tool Allowlists</sub></td>
    <td align="center" width="25%"><b>7 Sources · 50 Papers</b><br><sub>Federated Search, Zotero Sync<br>&amp; Map-Reduce Synthesis</sub></td>
    <td align="center" width="25%"><b>−79.9% / 2,800×</b><br><sub>461 kB Initial Entry Bundle<br>&amp; SHA-256 Parse Cache Hit</sub></td>
    <td align="center" width="25%"><b>iOS 26 Liquid Glass</b><br><sub>7 Theme Presets · Quick HUD<br>Video &amp; Wallpaper Engine</sub></td>
  </tr>
</table>

> [!NOTE]
> **100% Local-First**: All imported files, parsed chunks, `bge-m3` embeddings, mastery ledgers, research blackboards, and scoped agent memories reside in local SQLite (`WAL` mode). Provider API keys are encrypted exclusively in your native OS Keychain.

## Table of Contents

- [Install & Quick Start](#install--quick-start)
- [System Architecture](#system-architecture)
- [9 Specialized Agents & Dual-Track Anti-Hallucination](#9-specialized-agents--dual-track-anti-hallucination)
- [Five-Stage Empirical Research Workbench](#five-stage-empirical-research-workbench)
- [Cognitive Mastery & Five-Stage Learning Flow](#cognitive-mastery--five-stage-learning-flow)
- [iOS 26 Liquid Glass UI & Dynamic Wallpaper Engine](#ios-26-liquid-glass-ui--dynamic-wallpaper-engine)
- [Performance & Engineering Verification](#performance--engineering-verification)
- [Multi-Model Routing & Security Boundaries](#multi-model-routing--security-boundaries)
- [Repository Layout & Development](#repository-layout--development)
- [License](#license)

<a id="install--quick-start"></a>
## Install &amp; Quick Start

<table>
<tr>
<td width="50%" valign="top">

**Run from source in development**

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

Starts Vite HMR, the Tauri 2 Rust core, and the Python compute sidecar together. First launch opens a 3-step onboarding modal to configure your model API key.

</td>
<td width="50%" valign="top">

**Download KnowStar v0.7.0 Lite**

Choose the installer for your system on [GitHub Releases](https://github.com/zhaoxc857/Knowstar/releases/tag/v0.7.0). You can verify the download against `SHA256SUMS.txt` on the same page.

- Windows 10 / 11 x64 — `KnowStar_0.7.0_x64-setup.exe` (NSIS)
- macOS 12+ — `KnowStar_0.7.0_aarch64.dmg` for Apple Silicon or `KnowStar_0.7.0_x64.dmg` for Intel
- Debian / Ubuntu x86_64 — `KnowStar_0.7.0_amd64.deb`

Lite includes the Python sidecar. It downloads the `bge-m3` model and the Pandoc and Typst export tools on demand. The first download requires an internet connection.

**Keep a v1 backup before upgrading.** In v0.6.1, open Settings → Backup &amp; Sync and export a `.ksbackup` file outside your workspace. v0.7.0 exports local snapshots in v2 and reads both v1 and v2. WebDAV and S3 uploads still use v1. To roll back, restore the v1 backup into an empty workspace in v0.6.1, which cannot open v2 files.

Allow space for an unencrypted ZIP in the system temporary directory, a database copy during export, and staging and rollback files during restore. See the [release notes in Chinese](docs/releases/v0.7.0.md).

Multi-platform releases are triggered by a `v*` version tag or by manually dispatching the Release workflow. You can also initiate a release with `pnpm release`.

</td>
</tr>
</table>

> [!WARNING]
> **Prerequisites for source builds:** **Node.js ≥ 22**, **pnpm ≥ 10**, **Rust stable**, and **Python 3.12 + [uv](https://docs.astral.sh/uv/)**.
> Optional Pandoc and LibreOffice binaries on `PATH` enable rich DOCX export and legacy `.ppt`/`.doc` conversion (`scripts/fetch-export-bins.py` is also available).

<details>
<summary><b>Platform &amp; Dynamic Wallpaper Notes</b></summary>

- **Windows** — Renders on WebView2 and streams `.mp4`/`.webm` video wallpapers and Steam **Wallpaper Engine** assets via `http://ks-media.localhost` using HTTP `206 Partial Content` range slices without loading large video files into memory.
- **macOS** — For unnotarized local `.app` builds, run `xattr -cr /Applications/KnowStar.app` once after moving to `Applications`; secrets use macOS Keychain.
- **Linux** — Requires `libwebkit2gtk-4.1`, `libgtk-3`, and a Secret Service keyring daemon. Video wallpapers and CSS aurora animations automatically pause when the window blurs or minimizes.

</details>

<a id="system-architecture"></a>
## System Architecture

<p align="center">
  <img src="docs/brand/assets/readme-architecture.svg" alt="KnowStar 3-Layer Local-First Architecture: Layer 1 React 19 + TypeScript Liquid Glass UI, Learning Studio, 5-Stage Research Workbench, and isolated ks-sandbox micro-widgets; Layer 2 Tauri 2 Rust Core with 9 RBAC specialized agents, dual-track epistemic guard, checkpointed TaskRunner, hybrid RAG engine, and 7-provider academic gateway; Layer 3 local SQLite database (schema v17, WAL mode), Python 3.12 ONNX Sidecar, and native OS Keychain." width="100%">
</p>

KnowStar is structured as a three-layer local-first desktop system:

1. **React 19 Presentation & Workspace Layer (`apps/desktop/src`)** — Delivers the 3-tier translucent Liquid Glass UI, distraction-free Study Plans Home, dual-pane PDF/slide reader with clickable page citations, 5-stage Course learning workspace, 5-stage Research Workbench, and zero-IPC `ks-sandbox://` interactive micro-widgets.
2. **Rust Deterministic Core (`apps/desktop/src-tauri`)** — Manages SQLite transactions (schema v17, WAL mode), checkpointed multi-step `TaskRunner` & skill execution, `FTS5 + Cosine` hybrid RAG with material-fingerprint cache invalidation, the 9-agent RBAC `agent_loop`, dual-track epistemic validation (`epistemic.rs`), single-flight 7-provider academic search, and CS top-venue LaTeX / Typst / Pandoc / XMind exporters.
3. **Python 3.12 Compute Sidecar (`sidecar/ks_sidecar`)** handles PDF parsing and local embeddings over stdio JSON-RPC. Rust handles other document formats, OCR routing and Anki exports.

<a id="9-specialized-agents--dual-track-anti-hallucination"></a>
## 9 Specialized Agents &amp; Dual-Track Anti-Hallucination

<p align="center">
  <img src="docs/brand/assets/readme-agents-workflow.svg" alt="KnowStar 9 Specialized Agents Matrix: Top — 3 interactive learning agents (socratic-coach, feynman-examiner, misconception-diagnostician); Bottom — 6 full-lifecycle research agents across Stages 1-5 (literature-scout, research-design-advisor, dataset-architect, experiment-analyst, manuscript-drafter, claim-citation-auditor)." width="100%">
</p>

Each of KnowStar's **9 specialized agents** runs from an explicit `agent.yaml` state machine, bilingual (`en-US` / `zh-CN`) Jinja2 prompt templates, and a **hard Rust RBAC tool allowlist** (with native tool calling + cross-provider JSON-Action fallback):

* **Learning Agents (3 Interactive Cognitive Sessions)**
  * `socratic-coach` — 4-tier anti-spoiler scaffolding (clarify concept → isolate blocker → targeted hint → synthesis) calibrated to live KP mastery.
  * `feynman-examiner` — Active teach-back defense probing unstated assumptions, boundary counterexamples, and cross-domain transfer before recording mastery evidence.
  * `misconception-diagnostician` — Separates surface slips from conceptual bugs (`flawed_rule` vs. `invariant_rule`) and requires passing a **deterministic variant drill** to close the mistake loop.
* **Research Agents (6 Full-Lifecycle Blackboard Workflows)**
  * **① Topic & Literature** `literature-scout` — 7-provider federated search, bidirectional citation snowballing, and HITL PRISMA screening writes (`research_screening`).
  * **② Direction & Charter** `research-design-advisor` — Socratic RQ narrowing, falsifiable hypothesis trees, charter patch proposals (`research_charter`), and red-team methodological critique.
  * **③ Dataset Curation** `dataset-architect` — Source provenance & license checks, collection/cleaning/annotation JSON schemas, stratified/temporal splits, and train-test leakage audits (`research_dataset_spec`, protected by a **`frozen` write lock**).
  * **④ Experiments & Facts** `experiment-analyst` — Compute-fair baseline & ablation matrices, statistical test protocols, and anomaly attribution **strictly bound to SHA-256 `result_fact` codes (`{{fact:N###}}`)**.
  * **⑤ Manuscript Drafting** `manuscript-drafter` — Sectioned drafting pre-hydrated from full-stage blackboard state, plus deterministic invariant-guarded academic polish (preserving citations, math, and bound metrics).
  * **⑤ Claim & Citation Audit** `claim-citation-auditor` — Zero-token Rust deterministic linters + isolated fresh-context `Reasoner` textual entailment verification, with **physically zero prose-write or memory-write permissions**.

### Dual-Track Epistemic Contract (`Exploration` vs. `Grounded`)

| Dimension | `Exploration` Track (Stages ①–③ Default) | `Grounded` Track (Stages ④–⑤ Default) |
|---|---|---|
| **Purpose** | Encourages divergent brainstorming, cross-disciplinary analogies, and novel dataset/method ideation | Enforces zero unbacked claims across empirical analysis, literature synthesis, and manuscript prose |
| **Hypothesis Handling** | Permits unverified conjectures and automatically checks/prepends **`[Hypothesis]`** / **`[待验证假设]`** badges | Unrun experiments must be written `[TBD]` or bound to `pending` fact codes — never guessed |
| **Rust Deterministic Guard** | Scans DOIs, `[[cite:...]]`, `\cite{}`, and `{{fact:...}}` against SQLite + live tool outputs, **scrubbing fabricated identifiers** | Verifies every citation resolves in local SQLite, every `{{fact:N###}}` is `observed`, and flags unbound prose metrics |

### Scoped Agent Memory &amp; KV-Cache Prefix Stabilization

* **3-Scope Memory Ledger (`agent_memories`)** — Persists hypotheses, dataset schemas, learner weakness profiles, and preferences across `global`, `course`, and `research_project` scopes, editable via `AgentMemoryModal`.
* **Static Prefix Stabilization & Safe History Compaction** — Locks static system prompts and ordered tool definitions in `messages[0]` for high server-side LLM KV-Cache hit rates, while compacting long tool trajectories (`> 14` messages / `> 48k` chars) without breaking `Assistant(tool_calls) ↔ Tool` message pairing.

<a id="five-stage-empirical-research-workbench"></a>
## Five-Stage Empirical Research Workbench

| Module | Capabilities |
|---|---|
| **7 Federated Providers &amp; Zotero Sync** | Concurrent deduplicated search across **arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref, PubMed, and bioRxiv/medRxiv** (with server-side year filters and single-flight request coalescing); SSRF-safe &amp; DNS-pinned OA PDF ingestion; DOI/arXiv lookup; `.bib` / `.ris` / **Zotero local directory** import; **BibTeX / RIS / APA 7th / GB/T 7714-2015** export |
| **8-Table SQLite Research Blackboard** | Project-scoped persistent ledger: `research_charter`, `research_screening` (PRISMA), `paper_evidence`, `research_dataset_spec` (`frozen` guard), `result_fact` (CSV/JSON + SHA-256 provenance), `research_experiment_plan`, `manuscript_section`, and `claim_audit` |
| **50-Paper Map-Reduce Synthesis &amp; Peer Review** | Map-Reduce `compare-matrix` (CSV / Markdown / DOCX / PDF export) and dual-attribution `literature-review` scaling up to **50 papers**; **3-persona parallel `peer-review` + Area Chair meta-review**, rebuttal simulation, persisted Reproducibility Checklist, and `idea-spark` |
| **Deep Reading &amp; Citation Graph** | Paper Quick Card (TL;DR JSON), Keshav Three-Pass Deep Reading, and Bilingual Digest &amp; Equation Glossary; reader selection translation, equation breakdown &amp; page notes; locally cached 1-hop / 2-hop citation graph with year/citation/edge filters and 1-click OA PDF ingestion |
| **Top-Venue LaTeX &amp; Academic Export** | Export complete **CS top-venue (NeurIPS / ICLR / ACL / IEEE) LaTeX + BibTeX `.zip` source bundles**, Typst bibliography PDFs, Pandoc DOCX, Markdown, and mind maps (HTML / XMind / OPML) |

<a id="cognitive-mastery--five-stage-learning-flow"></a>
## Cognitive Mastery &amp; Five-Stage Learning Flow

* **Study-Plan-Focused Home & Flexible Workspaces** — A clean Home screen dedicated exclusively to **Today's Tasks** and **Study Plans**, paired with full **Courses** and **Standalone Single-File** workspaces supporting PDF, PPTX, DOCX, EPUB, Markdown, and TXT.
* **Five-Stage Learning Loop**:
  1. **Preview**: Course guides, prerequisite readiness checks, and diagnostic quizzes.
  2. **Study**: Brief / Standard / Deep lecture notes (with KaTeX math, Mermaid diagrams, and clickable `[[cite:chunkId|p.N]]` citations), KP extraction, checkpointed generation, and sandboxed KP interactive micro-widgets.
  3. **Practice**: Subject-weighted question generation, auto-grading, AI rubric subjective grading with appeals, past-exam import, and cross-concept `transfer-challenge` ("Spot the Flaw").
  4. **Mistakes**: Photo/screenshot OCR capture, AI error classification, `misconception-diagnostician` clinical repair, and variant drills.
  5. **Review**: FSRS spaced-repetition flashcards (exportable to **Anki `.apkg` / `.csv`**), mastery knowledge graphs, and cram sheets.
* **Contextual AI Tutor** — Hybrid `bge-m3` + FTS5 RAG and anti-spoiler mastery-aware streaming tutor drawer and Playground with persisted sessions across Course, Plan, Material, Knowledge Point, Mistake, Artifact, Paper, and Research Project scopes plus clickable page citations.
* **Skills Manager** — Includes **14 built-in learning skills**, **8 research skills**, and **12 community open-source skills** (34 workflows total) with enable/disable toggles, visual &amp; YAML custom skill editors, and standard **`SKILL.md`** / `.ksskill` import &amp; export.

<a id="ios-26-liquid-glass-ui--dynamic-wallpaper-engine"></a>
## iOS 26 Liquid Glass UI &amp; Dynamic Wallpaper Engine

* **Three-Tier Translucent Glass Design System** — Unified `--ks-glass-chrome-alpha`, `--ks-glass-surface-alpha`, and `--ks-glass-dense-alpha` surfaces with specular top-rim refraction, contrast scrims, and WCAG `reducedTransparency` opaque fallbacks.
* **7 Theme Presets & Top-Bar Quick Appearance HUD** — Switch instantly among `iOS 26 Frost`, `Midnight Aurora`, `Warm Parchment`, `Ocean Glass`, `Nebula Amethyst`, `Pure Minimal`, and `Custom`, or adjust opacity (`0.35–0.96`), blur (`0–40px`), saturation, and dim scrim live from the top-bar popover on any route.
* **Dynamic Video & Local Wallpaper Engine Integration** — Supports animated fluid aurora gradients, custom local images, up to `150 MiB` `.mp4`/`.webm` video wallpapers streamed via `ks-media://` HTTP `206` range chunks, and local Steam **Wallpaper Engine** (`workshop/content/431960` across `libraryfolders.vdf`) auto-discovery with automatic blur/visibility power-save pause and zero Agent token overhead.

<a id="performance--engineering-verification"></a>
## Performance &amp; Engineering Verification

<p align="center">
  <img src="docs/brand/assets/readme-evidence-chart.svg" alt="Left: Vite 8 production main entry JS reduced from 2,292.1 kB to 461.3 kB (-79.9%) and gzip from 650.2 kB to 128.7 kB (-80.2%). Right: Python Sidecar SHA-256 content-hash cache hits accelerate digital PDF parsing by 2,800.7x, scanned PDF OCR by 1,753.9x, vision image prep by 363.8x, and bge-m3 ONNX embedding batches by 248.5x." width="100%">
</p>

| Subsystem | Optimization &amp; Verified Benchmark |
|---|---|
| **Route &amp; Vendor Code-Splitting** | 13/14 routes lazy-loaded with `preloadRouteForPathname` + async `pdfjs-dist` / `mermaid` / `katex` chunks, shrinking main entry JS from `2,292.08 kB` to **`461.29 kB` (`128.67 kB` gzip, `−79.9%`)** |
| **Sidecar SHA-256 Content-Hash Caches** | Thread-safe SHA-256 LRU caches across document parsing (with on-disk slide/image verification), vision scaling (`363.8×`), and length-sorted `bge-m3` ONNX batches (`248.5×`), cutting digital PDF cache hits from `711.5 ms` to **`0.25 ms` (`2,800.7×`)** |
| **SQLite WAL &amp; 60fps Stream Batching** | SQLite tuned with `WAL + synchronous=NORMAL + temp_store=MEMORY + 256MB mmap` and hot composite indexes; LLM token streaming flushes the first chunk in `0ms` and batches subsequent tokens into `16ms` frames |
| **Automated tests and contracts** | [CI](.github/workflows/ci.yml) covers Rust, frontend, Python sidecar, offline end-to-end and cross-stack contract tests. The [v0.7.0 development notes in Chinese](docs/v0.7.0-development.md) describe how to measure local backup memory use and interpret the results. |

<a id="multi-model-routing--security-boundaries"></a>
## Multi-Model Routing &amp; Security Boundaries

Defaults to **DeepSeek** and supports **Anthropic Claude**, **Google Gemini**, **OpenAI**, and any **OpenAI-compatible endpoint** (Ollama, vLLM, LM Studio, OpenRouter, SiliconFlow), with independent role routing across **`Main`**, **`Reasoner`**, **`Fast`**, and **`Vision`**.

<p align="center">
  <img src="https://img.shields.io/badge/DeepSeek-4D6BFE?style=flat-square" alt="DeepSeek">
  <img src="https://img.shields.io/badge/Claude-D97757?style=flat-square" alt="Claude">
  <img src="https://img.shields.io/badge/OpenAI-412991?style=flat-square" alt="OpenAI">
  <img src="https://img.shields.io/badge/Gemini-4285F4?style=flat-square" alt="Gemini">
  <img src="https://img.shields.io/badge/OpenRouter-6467F2?style=flat-square" alt="OpenRouter">
  <img src="https://img.shields.io/badge/SiliconFlow-7C3AED?style=flat-square" alt="SiliconFlow">
  <img src="https://img.shields.io/badge/Qwen-615CED?style=flat-square" alt="Qwen">
  <img src="https://img.shields.io/badge/GLM-3B5BDB?style=flat-square" alt="GLM">
  <img src="https://img.shields.io/badge/Kimi-1A1A1A?style=flat-square" alt="Kimi">
  <img src="https://img.shields.io/badge/Ollama-555555?style=flat-square" alt="Ollama">
  <img src="https://img.shields.io/badge/vLLM-0F62FE?style=flat-square" alt="vLLM">
  <img src="https://img.shields.io/badge/LM_Studio-10A37F?style=flat-square" alt="LM Studio">
</p>

### Connect a ChatGPT plan

Choose **ChatGPT** during setup or open the ChatGPT plan card in model settings. Select **Continue with ChatGPT**, choose an account and workspace in your browser, and separately allow plan usage. In KnowStar, choose a model for one tutor conversation or set it as the main model for the app. Signing in leaves your existing model choices intact.

Eligible requests use your plan allowance or credits. Check [ChatGPT usage](https://chatgpt.com/settings/usage) for usage and limits. KnowStar excludes these requests from API price estimates and disables automatic provider failover for plan connections. Prompts, selections and relevant material included in a request are sent to OpenAI. The OS credential store keeps credentials outside workspace backups. Reconnect after signing out or add a connection on a new device.

See the [OpenAI open-source integration guide](https://developers.openai.com/siwc/token-sharing-open-source) and [preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) for availability and supported capabilities.

Defense-in-depth boundaries include **OS Keychain API secret storage**, **hard RBAC per-agent tool allowlists**, **frozen dataset write locks**, **zero-IPC `ks-sandbox://` widget isolation**, **TOCTOU-safe `ks-media://` canonical path containment**, and **per-hop DNS-pinned SSRF protection** for OA PDF downloads.

### Switch models and skills in the tutor

In the tutor drawer or Playground, click the model name under the message box, or type `/model` on a new line and press Enter. Search by model or provider, use ↑ and ↓ to navigate, then press Enter to select or Esc to cancel. The next message uses that model. Your history and draft stay in place. KnowStar saves the choice for this chat on this device. Select **Use role default** to follow Settings again.

Type `/` at the start of a line to browse commands and skills. Use `/smart` to toggle automatic skill selection, or choose up to four skills by name. Click a selected skill above the message box to remove it.

### Use the floating timer

Choose a 15, 25 or 45 minute focus session on the home screen. Starting a session opens a draggable, always-on-top clock. Closing it keeps the timer running. Click the countdown in the top bar or the window button on the home card to bring it back. After a focus session, you can start a five-minute break.

<a id="repository-layout--development"></a>
## Repository Layout &amp; Development

```text
knowstar/
├── agents/                      # 9 specialized agent manifests (agent.yaml + zh-CN/en-US Jinja2 prompts)
├── apps/desktop/
│   ├── public/                  # Master KnowStar vector emblem (logo.svg) & static assets
│   ├── src/                     # React 19 + TypeScript UI (14 routes, Liquid Glass, Learning & Research studios)
│   └── src-tauri/               # Rust core (SQLite schema v17, agent_loop, epistemic guard, custom protocols)
├── docs/brand/assets/           # Brand banner & system architecture vector diagrams
├── packages/interactive-templates/ # Sandboxed KP-scoped interactive micro-widget templates
├── scripts/                     # Export binary fetcher (fetch-export-bins.py) & 4x-supersampled desktop icon generator (generate_icons.py)
├── sidecar/                     # Python 3.12 JSON-RPC worker for PDF parsing and local embeddings
├── skills/                      # 34 skills: builtin/ (14 learning), research/ (8), community/ (12), and _shared/
└── tests/e2e/                   # Cross-stack 3-way contracts, 8 offline frontend E2E suites, Rust & Sidecar E2E
```

```bash
# Run full static checks, unit suites, and cross-stack contract verification
pnpm ipc:check
pnpm lint && pnpm typecheck && pnpm test
cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
uv --directory sidecar run pytest -v
uv --directory sidecar run pytest -c ../tests/e2e/pytest.ini ../tests/e2e/contracts -v
```

| Extension Goal | Entry Point |
|---|---|
| Add or modify a specialized agent | Author `agents/<id>/agent.yaml` + bilingual prompts, register in `apps/desktop/src-tauri/src/agents/registry.rs`, and sync `tests/e2e/contracts/test_contracts.py` |
| Add a blackboard table or Tauri command | Add migrations in `apps/desktop/src-tauri/migrations/`. After changing a Rust command or input type, run `pnpm ipc:sync`, review the generated registry, then run `pnpm ipc:check` to verify the frontend arguments. |
| Author or import a skill | Add `skill.yaml` / `SKILL.md` under `skills/{builtin,research,community}/`, or create &amp; export `.ksskill` bundles visually in the Skills Manager |
| Regenerate desktop app icons | Install the frontend dependencies, update `apps/desktop/public/logo.svg` and run `uv run --with pillow python scripts/generate_icons.py`. Add `--verify` to check existing files only. |

See [CONTRIBUTING.md](CONTRIBUTING.md) for bilingual i18n parity rules and contribution conventions.

<p align="center">
  <a href="https://star-history.com/#zhaoxc857/Knowstar&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date&theme=dark" />
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" />
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" width="640" />
    </picture>
  </a>
</p>

<a id="license"></a>
## License

Licensed under [**AGPL-3.0**](LICENSE). Third-party open-source notices are documented in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md), and per-pack community skill attributions live in [skills/community/THIRD_PARTY_NOTICES.md](skills/community/THIRD_PARTY_NOTICES.md).

### Acknowledgements

The custom dynamic wallpaper, local Steam Wallpaper Engine workshop discovery, and power-saving UX drew inspiration from [dsh-wallpaper-engine](https://github.com/elysia395/dsh-wallpaper-engine) (MIT), implemented independently over KnowStar's Rust `ks-media://` protocol and React UI.
