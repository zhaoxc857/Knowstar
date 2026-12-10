<p align="center">
  <img src="docs/brand/assets/knowstar-banner.svg" alt="KnowStar · 智星" width="100%">
</p>

<h1 align="center">KnowStar · 智星</h1>

<p align="center">
  <b>A Local-First Cognitive Runtime for Deep Learning &amp; Empirical Research</b><br>
  <sub>Scaffolding without spoilers · Ideation with boundaries · Claims with provenance · Auditing with zero write rights</sub>
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases"><img src="https://img.shields.io/badge/Desktop-Tauri%202%20%C2%B7%20Rust-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2"></a>
  <a href="https://react.dev/"><img src="https://img.shields.io/badge/UI-React%2019%20%C2%B7%20Liquid%20Glass-61DAFB?logo=react&logoColor=111827" alt="React 19"></a>
  <a href="#the-nine-star-constellation"><img src="https://img.shields.io/badge/Agents-9%20RBAC%20Specialists-6366F1" alt="9 Specialized Agents"></a>
  <a href="#how-the-dual-loop-runtime-works"><img src="https://img.shields.io/badge/Blackboard-SQLite%20WAL%20%C2%B7%20FTS5-003B57?logo=sqlite&logoColor=white" alt="SQLite WAL"></a>
  <a href="sidecar/pyproject.toml"><img src="https://img.shields.io/badge/Sidecar-Python%203.12%20%C2%B7%20ONNX-3776AB?logo=python&logoColor=white" alt="Python 3.12 Sidecar"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-34A853" alt="License: AGPL-3.0"></a>
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#how-the-dual-loop-runtime-works"><b>How it works</b></a> ·
  <a href="#evidence"><b>Evidence</b></a> ·
  <a href="#the-nine-star-constellation"><b>Nine-Star Agents</b></a> ·
  <a href="#more-capabilities"><b>Capabilities</b></a> ·
  <a href="CONTRIBUTING.md"><b>Develop</b></a>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <b>English</b> · <a href="README.md">中文</a>
</p>

<p align="center">
  <img src="docs/brand/assets/readme-compare.svg" alt="Closing comparison. Left: a generic chat-with-PDF tool freely hallucinates a fake DOI and an unbacked 94.8% metric, declaring the section ready for submission. Right: KnowStar's Grounded epistemic guard and zero-write-privilege auditor return RED to block ghost citations and unbound numbers, turning GREEN only after binding verified library chunks and SHA-256 empirical facts." width="100%">
</p>
<p align="center"><sub>The same research prompt, two endings. Fluent prose is not scientific evidence — the runtime asks for local provenance.</sub></p>

A model's **linguistic fluency** is not its **epistemic reliability**. Drop raw LLM weights into an unguarded chat window and they hand out instant answers that short-circuit human memory consolidation, lose methodological constraints across multi-week research projects, and smoothly fabricate non-existent DOIs, page numbers, and $p$-values — ending with *"your section is ready for submission."*

**KnowStar (智星)** is a local-first learning and empirical research desktop runtime built with **Rust (Tauri 2), React 19, and a Python ONNX Sidecar**. Between probabilistic models and your local knowledge corpus it places a **Dual-Loop Cognitive & Epistemic Runtime** that lifts hypotheses, literature evidence, frozen dataset schemas, empirical results, learner mastery, and tool permissions out of fragile chat transcripts and hands them to local SQLite ledgers and deterministic Rust guards:

* **Externalized state ledgers** — Research projects run over an **8-table SQLite Research Blackboard** (Charter, PRISMA Screening, Evidence Matrix, Dataset Specs, SHA-256 `result_fact` Registry, Experiment Plans, Manuscript Sections, and Claim Audits). Learning workspaces run over an evidence-backed **Cognitive Mastery Engine** (`learning_evidence` + FSRS interleaved scheduling) rather than relying on the model to "remember."
* **Dual-track epistemic contracts** — The runtime separates **`Exploration`** (creative ideation: encourages bold cross-disciplinary conjectures tagged `[Hypothesis]` while scrubbing fabricated DOIs) from **`Grounded`** (contracted reporting: requires every bibliographic citation to resolve in SQLite and every empirical metric to bind to an `observed` SHA-256 `result_fact`).
* **Physically separated drafting, linting, and auditing** — `manuscript-drafter` authors sections from pre-hydrated blackboard state with invariant-guarded academic polish; zero-token Rust linters check citations and numeric drift; an isolated fresh-context `claim-citation-auditor` verifies textual entailment with **physically zero prose-write or memory-write permissions**.

<table>
  <tr>
    <td align="center" width="25%"><b>−79.9%</b><br><sub>initial JS entry bundle<br>2,292 kB → 461 kB</sub></td>
    <td align="center" width="25%"><b>2,800×</b><br><sub>SHA-256 content-hash cache<br>PDF parse hit speedup</sub></td>
    <td align="center" width="25%"><b>9 + 33</b><br><sub>RBAC-isolated agents &amp;<br>composable local skills</sub></td>
    <td align="center" width="25%"><b>1,399</b><br><sub>unit tests, 3-way contracts<br>&amp; E2E specification cases</sub></td>
  </tr>
</table>

> [!NOTE]
> KnowStar is **100% Local-First**: every slide deck, paper PDF, `bge-m3` embedding vector, research blackboard, and scoped agent memory lives in local SQLite (`WAL` mode). API keys reside exclusively in your native OS Keychain with zero plaintext secrets on disk and zero telemetry.

## Table of Contents

- [Install](#install)
- [Your First Session](#your-first-session)
- [How the Dual-Loop Runtime Works](#how-the-dual-loop-runtime-works)
- [Evidence](#evidence)
- [The Nine-Star Constellation](#the-nine-star-constellation)
- [More Capabilities](#more-capabilities)
- [Supported Models](#supported-models)
- [Permissions & Security](#permissions--security)
- [For Developers](#for-developers)
- [License](#license)

<a id="install"></a>
## Install

<table>
<tr>
<td width="50%" valign="top">

**Run from source** (hot-reloading desktop studio)

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

First launch opens a 3-step onboarding wizard to connect your preferred LLM provider (DeepSeek by default) and verify connectivity.

</td>
<td width="50%" valign="top">

**Build native desktop installer** (bundles Sidecar)

```bash
pnpm build
```

Installers are emitted under `apps/desktop/src-tauri/target/release/bundle/`:

- Windows 10 / 11: NSIS `-setup.exe` / `.msi` (WebView2)
- macOS 12+: `.dmg` / `.app` (Apple Silicon & Intel)
- Linux x86_64: `.AppImage` / `.deb`

</td>
</tr>
</table>

> [!WARNING]
> **Toolchain prerequisites for building from source:** **Node.js ≥ 22**, **pnpm ≥ 10**, **Rust stable**, and **Python 3.12 + [uv](https://docs.astral.sh/uv/)**.
> Running `uv sync` inside `sidecar/` installs `pymupdf`, `rapidocr`, and `onnxruntime`. Optional Pandoc / LibreOffice binaries on `PATH` enable rich DOCX export and legacy `.ppt`/`.doc` conversion.

<details>
<summary><b>Platform notes &amp; Wallpaper Engine integration</b></summary>

- **Windows** — Uses WebView2 and streams local `.mp4`/`.webm` wallpapers over `http://ks-media.localhost` via HTTP `206 Partial Content` range slices. If Steam **Wallpaper Engine** is installed, open **Settings → Appearance** to auto-scan `workshop/content/431960` across all `libraryfolders.vdf` drives.
- **macOS** — Self-built ad-hoc `.app` bundles can be cleared from Gatekeeper quarantine via `xattr -cr /Applications/KnowStar.app`; API secrets are stored in macOS Keychain.
- **Linux** — Requires `libwebkit2gtk-4.1`, `libgtk-3`, and a Secret Service keyring daemon. Video wallpapers and CSS aurora animations automatically pause on window blur or minimization to conserve battery.

</details>

<a id="your-first-session"></a>
## Your First Session

Try either closed loop to see how externalized state changes model behavior:

```text
〉 Learning loop: Create a Course → import a lecture PDF → run a Preview diagnostic → open socratic-coach for anti-spoiler guided problem solving
〉 Research loop: Create a Research Project → ① scout & screen 5 papers → ② lock a Research Charter with research-design-advisor → ⑤ draft a section & run claim-citation-auditor
```

After running an agent, inspect three runtime surfaces:

| Where to look | What it tells you |
|---|---|
| **Epistemic Track Pill** | Active `Exploration` vs. `Grounded` contract on the workbench header, plus the live `EpistemicValidationReport` violation/sanitization inspector |
| **5-Stage Blackboard** | Stage KPIs and the 8 SQLite tables: PRISMA inclusion rationale, `frozen`-guarded dataset schemas, SHA-256 `result_fact` entries, and per-claim entailment verdicts |
| **Memory & Task Drawers** | `AgentMemoryModal` (`global` / `course` / `research_project` pinned findings & learner weakness profiles) and `TaskDrawer` checkpointed step logs & token cost ledger |

<a id="how-the-dual-loop-runtime-works"></a>
## How the Dual-Loop Runtime Works

<p align="center">
  <img src="docs/brand/assets/readme-pipeline.svg" alt="KnowStar Dual-Loop Pipeline: multi-format files and 7-source search populate the SQLite blackboard and mastery ledger, bind one of 9 RBAC agents and a frozen KV-cache prompt prefix, and enter AgentLoopRuntime across preHydrate, prefixFreeze, rbacToolExec, historyCompact, and epistemicGuard before passing the independent audit gate and distilling scoped memories." width="100%">
</p>

Instruction-tuned models exhibit two systematic runtime failures in academic work: **Epistemic Drift** — where tentative early-turn conjectures are re-ingested as hard facts in later turns, spawning plausible fake DOIs and unbacked metrics; and **Spoiler Collapse** — where helpfulness priors cause the model to dump complete solutions instead of guiding learner retrieval. Prompt engineering alone cannot fix either failure because prompts sit inside the same probabilistic attention window.

KnowStar wraps probabilistic reasoning inside a **deterministic Rust outer loop**:

```text
Inner Loop · Probabilistic Model  inquire → hypothesize → synthesize → draft → explain
Outer Loop · Deterministic Rust   hydrate → freeze_prefix → rbac_gate → compact_pairs → epistemic_verify → commit / scrub / reject
```

| Layer | Mechanism | Runtime Role |
|---|---|---|
| 1 · State Pre-Hydration (`preHydrate`) | Injects SQLite charter, evidence summaries, mastery & scoped memories | Externalizes long-horizon truth out of chat history so constraints never drift |
| 2 · Prefix Freezing (`prefixFreeze`) | Locks static system prompt + ordered tool defs in `messages[0]`; dynamic context in `messages[1]` | Zero timestamp churn in the static prefix, maximizing server-side LLM KV-Cache hits |
| 3 · Hard RBAC & State Locks | Per-agent `allowed_tools` + dataset `frozen` write lock + `boundFactCodes` verification | Physically blocks unauthorized mutations and prevents silent overwriting of frozen dataset baselines |
| 4 · Epistemic Post-Guard (`epistemicGuard`) | `epistemic.rs` scans prose DOIs, `[[cite:...]]`, `\cite{}`, `{{fact:...}}`, and quantitative sentences | Scrubs fabricated identifiers in `Exploration` mode and enforces strict DB/fact resolution in `Grounded` mode |

<details>
<summary><b>Dual-Track Epistemic Protocol: Exploration vs. Grounded</b></summary>

| Dimension | `Exploration` Track (Default for Stages ①–③) | `Grounded` Track (Default for Stages ④–⑤) |
|---|---|---|
| **Goal** | Unleashes cross-disciplinary analogies, novel hypotheses, and dataset schema ideation without premature censorship | Guarantees every bibliographic reference and empirical metric in analysis and manuscripts has verifiable local provenance |
| **Hypothesis Policy** | Unverified conjectures are permitted and automatically checked/badged with `[Hypothesis]` / `[待验证假设]` | Unrun experiments must be marked `[TBD]` or bound to `pending` fact codes — never guessed |
| **Rust Guard Action** | Cross-checks identifiers against SQLite + current-turn `tool_trace`, scrubbing fake DOIs/IDs into `[Blocked Unverified ID]` | Requires every citation to resolve in SQLite, every `{{fact:N###}}` to be `observed`, and flags unbound prose metrics |

</details>

<a id="evidence"></a>
## Evidence

### Bundle Convergence & Multi-Tier Content-Hash Caching

<p align="center">
  <img src="docs/brand/assets/readme-evidence-chart.svg" alt="Left: Vite 8 production main entry JS reduced from 2,292.1 kB to 461.3 kB (-79.9%) and gzip from 650.2 kB to 128.7 kB (-80.2%). Right: Python Sidecar SHA-256 content-hash cache hits accelerate digital PDF parsing by 2,800.7x, scanned PDF OCR by 1,753.9x, vision image prep by 363.8x, and bge-m3 ONNX embedding batches by 248.5x." width="100%">
</p>

Academic studios bundle heavy engines (`pdfjs-dist`, `katex`, `mermaid`, `elk`, `cytoscape`). KnowStar converts **12 of 13 routes into preloadable lazy chunks (`preloadRouteForPathname`)**, isolates `pdfjs-dist` into an on-demand vendor chunk, and pairs SQLite `WAL + 256MB mmap` with SHA-256 content-hash caches across the Rust core and Python Sidecar:

| Measured Benchmark (Windows x64 · Vite 8.4 · Python 3.12 + ONNXRuntime) | Pre-Optimization | Verified Result | Delta |
|---|---|---|---|
| Main entry JS chunk (Raw / Gzip) | `2,292.08 kB` / `650.18 kB` | **`461.29 kB` / `128.67 kB`** | **−79.87% / −80.21%** |
| Sidecar digital PDF `parse_document` (SHA-256 cache hit) | `711.51 ms` | **`0.254 ms`** | **2,800.7× faster** |
| Sidecar scanned PDF + RapidOCR parse (SHA-256 cache hit) | `928.15 ms` | **`0.529 ms`** | **1,753.9× faster** |
| Vision figure downscale &amp; encode (`2400×1600 → 1280px` hit) | `113.02 ms` | **`0.311 ms`** | **363.8× faster** |
| `bge-m3` INT8 ONNX 16-chunk embedding (length-sorted + cache) | `1,492.96 ms` | **`6.009 ms`** | **248.5× faster** |

### Storage, Concurrency & Engineering Verification

* **Single-flight 7-provider academic search** — Concurrent identical searches across arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref, PubMed, and bioRxiv/medRxiv share one upstream flight via `INFLIGHT_SEARCHES` (`OnceCell` + RAII `Drop` cleanup guard), protecting upstream rate limits.
* **Zero-TTFT-penalty 60fps stream batching** — `tutor/stream.rs` flushes the first non-empty token chunk immediately (`0ms` overhead) and coalesces rapid subsequent chunks into `16ms` frames.
* **Tool-pair-safe history compaction** — Long agent trajectories (`> 14` messages or `> 48k` chars) deterministically compact middle tool turns while mathematically preserving `Assistant(tool_calls) ↔ Tool(tool_call_id)` adjacency across all message prefix shapes.
* **Continuous verification matrix** — Backed by **`477` Rust unit tests** (`cargo clippy --all-targets -- -D warnings` zero warnings), **`236` Vitest unit tests**, **`51` Sidecar tests**, **`38` cross-stack 3-way parity contracts** (verifying 100% equality across Rust `#[tauri::command]`, `lib.rs`, TypeScript IPC wrappers, 9 agent manifests, and bilingual `zh-CN`/`en-US` locale keys), **`57` Sidecar JSON-RPC E2E tests**, **`168` offline frontend E2E tests (8/8 suites green)**, and **`597` milestone E2E specification cases**.

<a id="the-nine-star-constellation"></a>
## The Nine-Star Constellation

<p align="center">
  <img src="docs/brand/assets/readme-star-map.svg" alt="KnowStar Nine-Star Agent Constellation: anchored on the central SQLite Blackboard & Mastery Core, flanked on the left by the Learning Triad (socratic-coach, feynman-examiner, misconception-diagnostician) and on the right by the 6-agent Empirical Research Hexad (literature-scout, research-design-advisor, dataset-architect, experiment-analyst, manuscript-drafter, claim-citation-auditor)." width="100%">
</p>

KnowStar organizes specialized intelligence into **nine RBAC-isolated agents** orbiting the central SQLite ledger: three interactive learning specialists on the left wing and six full-lifecycle research specialists across Stages ①–⑤ on the right wing. Each agent owns a dedicated `agent.yaml` state machine, bilingual Jinja2 prompts, and a minimal tool allowlist.

<details>
<summary><b>Full 9-Agent RBAC &amp; Invariant Matrix</b></summary>

| Star | Agent ID | Domain / Stage | Core Mechanism &amp; Hard RBAC Boundary |
|---|---|---|---|
| **Qiming** | `socratic-coach` | Learning · Guided Solving | 4-tier anti-spoiler scaffolding calibrated to live KP mastery |
| **Wenjin** | `feynman-examiner` | Learning · Teach-Back | Probes plain-language explanations, boundary counterexamples, and transfer before logging mastery evidence |
| **Xiwei** | `misconception-diagnostician` | Learning · Clinical Repair | Contrasts `flawed_rule` vs. `invariant_rule`; requires passing a **deterministic variant drill** to resolve |
| **① Xuntian** | `literature-scout` | Research · Topic &amp; Search | 7-source federated search, citation snowballing, and HITL PRISMA screening ledger writes |
| **② Dingpan** | `research-design-advisor` | Research · Charter Design | Socratic RQ scoping, falsifiable hypothesis trees, `propose_charter_patch`, and red-team critique |
| **③ Zhuji** | `dataset-architect` | Research · Dataset Curation | Provenance/license checks, annotation JSON schemas, stratified/temporal splits, decontamination checks, and `frozen` lock enforcement |
| **④ Gewu** | `experiment-analyst` | Research · Empirical Analysis | Fair baseline &amp; ablation matrices, statistical test protocols, and anomaly attribution **bound to SHA-256 `result_fact` codes** |
| **⑤ Zhibi** | `manuscript-drafter` | Research · Section Drafting | Blackboard-prehydrated drafting plus invariant-guarded academic polish (preserving citations, equations &amp; bound metrics) |
| **⑤ Sixian** | `claim-citation-auditor` | Research · Isolated Audit | Zero-token Rust linters + isolated `Reasoner` entailment checks; **physically zero prose-write or memory-write permissions** |

</details>

<a id="more-capabilities"></a>
## More Capabilities

| | |
|---|---|
| **5-Stage Research Workbench** | Progressive stepper (`① Topic & Literature → ② Direction & Charter → ③ Dataset Curation → ④ Experiments & Facts → ⑤ Manuscript & Audit`) with stage KPIs, live `EpistemicMode` switching, and 1-click specialist launch |
| **7 Providers &amp; Zotero Sync** | Concurrent search across arXiv, DBLP, OpenAlex, Semantic Scholar, Crossref, PubMed, and bioRxiv/medRxiv; DOI/arXiv lookup; `.bib`/`.ris`/Zotero local directory import; BibTeX, RIS, APA 7th, and GB/T 7714-2015 export |
| **50-Paper Synthesis &amp; Peer Review** | Map-Reduce `compare-matrix` (CSV/MD/DOCX/PDF export) and dual-attribution `literature-review` up to 50 papers; 3-persona parallel `peer-review` + Area Chair meta-review, rebuttal simulation, Reproducibility Checklist, and 2-hop citation graph |
| **Focused Study-Plan Home &amp; 5-Stage Learning** | Distraction-free Home focused solely on Today's Tasks and Study Plans; Course and Single-File studios span Preview, 3-tier Lecture Notes, AI Rubric Grading with appeals, Photo-OCR Mistakes, FSRS Flashcards, and `transfer-challenge` |
| **Contextual AI Tutor** | Hybrid `bge-m3` + FTS5 RAG and mastery-aware anti-spoiler streaming tutor drawer and Playground with persisted sessions across Course, Plan, Material, Knowledge Point, Mistake, Artifact, Paper, and Research Project scopes |
| **Skills Manager** | Ships 13 learning skills, 8 research skills, and 12 community open-source skills (33 total) with toggles, visual &amp; YAML custom skill editors, and **`SKILL.md`** / `.ksskill` package import &amp; export |
| **iOS 26 Liquid Glass &amp; Wallpaper Engine** | Unified 3-tier translucent glass tokens, 7 theme presets, and a top-bar Quick Appearance Popover HUD; supports `.mp4`/`.webm` video wallpapers, local Steam **Wallpaper Engine** (`431960`) workshop scanning, and focus/visibility power-save auto-pause at zero Agent token cost |
| **Scoped Agent Memory Ledger** | Persistent SQLite `agent_memories` across `global`, `course`, and `research_project` scopes with pin, edit, keyword recall, and unpinned pruning |
| **Top-Venue LaTeX &amp; Anki Export** | Export **CS top-venue (NeurIPS / ICLR / ACL / IEEE) LaTeX + BibTeX `.zip` source bundles**, Typst bibliography PDFs, Pandoc DOCX, Markdown, Anki (`.apkg` / `.csv`), and mind maps (HTML / XMind / OPML) |

<a id="supported-models"></a>
## Supported Models

Ships with first-class **DeepSeek** defaults and native support for **Anthropic Claude**, **Google Gemini**, **OpenAI**, and any **OpenAI-compatible endpoint** (Ollama, vLLM, LM Studio, OpenRouter, SiliconFlow, etc.).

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

Route workloads independently across four model roles — **`Main`** (interactive &amp; drafting), **`Reasoner`** (deep reasoning &amp; isolated entailment auditing), **`Fast`** (lightweight summaries &amp; tagging), and **`Vision`** (diagram &amp; photo-mistake understanding) — with live local token &amp; cost tracking.

<a id="permissions--security"></a>
## Permissions &amp; Security

Six deterministic boundaries stay active regardless of prompt instructions:

| | |
|---|---|
| **Hard RBAC Tool Allowlists** | `ToolRegistry` enforces per-agent `allowed_tools`; `claim-citation-auditor` holds zero prose-write tools, and `SaveAgentMemoryTool` blocks cross-scope privilege escalation |
| **Frozen Dataset Write Lock** | Once a dataset spec reaches `frozen` status, the `upsert_dataset_spec` agent tool refuses mutation with a non-destructive advisory unless explicitly unfrozen by the user |
| **`ks-sandbox://` Micro-Widget Isolation** | Interactive HTML widgets execute inside an isolated `ks-sandbox://` custom origin granted zero Tauri IPC permissions in `capabilities/default.json` |
| **`ks-media://` Traversal Containment** | Video and Steam Workshop media requests enforce percent-decoded segment checks, `ParentDir` rejection, and per-request `canonicalize` prefix containment (TOCTOU-safe), skipping executable `application` items |
| **SSRF &amp; Per-Hop DNS Pinning** | Open-Access PDF ingestion validates resolved IPs across every redirect hop, blocking loopback, link-local, and private network ranges |
| **OS Keychain Secret Storage** | Provider API keys (including Semantic Scholar keys) are stored solely in Windows Credential Manager, macOS Keychain, or Linux Secret Service |

<a id="for-developers"></a>
## For Developers

```bash
pnpm --dir apps/desktop lint && pnpm --dir apps/desktop typecheck
pnpm --dir apps/desktop test                                                  # Vitest unit suite
cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml                  # Rust core test suite
uv --directory sidecar run pytest -v                                          # Python Sidecar tests
uv --directory sidecar run pytest -c ../tests/e2e/pytest.ini ../tests/e2e/contracts -v
```

| What you want to do | Where to start |
|---|---|
| Add or refine a specialized agent | Author `agents/<id>/agent.yaml` + `prompts/{en-US,zh-CN}.md.j2`, mount in `apps/desktop/src-tauri/src/agents/registry.rs`, and update `EXPECTED_AGENT_IDS` in `tests/e2e/contracts/test_contracts.py` |
| Add an agent tool or blackboard table | Add SQLite migration under `apps/desktop/src-tauri/migrations/`, implement tool in `src-tauri/src/tools/`, and keep 3-way parity across `#[tauri::command]`, `lib.rs`, and `apps/desktop/src/lib/*.ts` |
| Add a built-in or custom skill | Place `skill.yaml` or `SKILL.md` under `skills/{builtin,research,community}/`, or author &amp; export `.ksskill` bundles visually inside the in-app Skills Manager |
| Regenerate all 50 platform icons | Edit `apps/desktop/public/logo.svg` and run `uv --directory sidecar run python ../scripts/generate_icons.py --verify` (4× PyMuPDF supersampling + Pillow Lanczos) |

Every user-facing string must exist in **both** `zh-CN.json` and `en-US.json` with identical `{placeholder}` tokens (enforced by CI contract checks). See [CONTRIBUTING.md](CONTRIBUTING.md) for conventions.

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

Licensed under [**AGPL-3.0**](LICENSE) (GNU Affero General Public License v3.0). Third-party open-source notices and community skill attributions are documented in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md).

### Acknowledgements

The desktop **iOS 26 Liquid Glass, dynamic video wallpaper, and local Steam Wallpaper Engine workshop power-saving** UX was inspired by [@elysia395](https://github.com/elysia395)'s [dsh-wallpaper-engine](https://github.com/elysia395/dsh-wallpaper-engine) (MIT) and implemented independently in KnowStar's Rust `ks-media://` protocol and React rendering layer without upstream source code. Documentation structure and dual-loop runtime exposition pay tribute to [Tianshu-harness](https://github.com/Primordial-Order/Tianshu-harness).
