
<h1 align="center">
  <img src="docs/brand/assets/knowstar-en.webp" width="100%" alt="KnowStar · Read the page. Try it yourself.">
</h1>

<p align="center">
  <strong>A local-first AI study app for your desktop.</strong><br>
  Ask as you read. Trace answers to the source.
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><strong>Download</strong></a>&ensp;·&ensp;<a href="docs/examples/conditional-probability-en.pdf">Sample PDF</a>&ensp;·&ensp;<a href="docs/learning-tools.md">Guide</a>&ensp;·&ensp;<a href="README.md">简体中文</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/assets/reader-en-dark.png">
  <img src="docs/brand/assets/reader-en.png" width="100%" alt="A probability lesson alongside a tutor explaining how the denominator changes when you switch clubs. The answer cites page 1.">
</picture>

<p align="center"><sub>Reader and Contextual AI Tutor · Sample conversation</sub></p>

## What if the condition changes?

In the [sample lesson](docs/examples/conditional-probability-en.pdf), 40 of the 100 students belong to the photo club, 30 to the running club and 12 to both. Pick from the running club and the denominator is 30. Pick from the photo club and it changes to 40.

**Pick a student at random from outside the running club. What's the probability they belong to the photo club?**

<details>
<summary><code>/hint</code>　Show just the first step</summary>

Cover the entire running club circle, including the overlap. Of the students you can still pick, how many are inside the photo club circle?

</details>

<details>
<summary><code>/check</code>　Check the denominator and the result</summary>

There are 100 − 30 = 70 students outside the running club. Of those, 40 − 12 = 28 belong to the photo club. You're choosing from those 70 students, so the probability is **28 ÷ 70 = 40%**.

Compare your reasoning with [page 2 of the lesson](docs/examples/conditional-probability-en.pdf#page=2). For another problem, ask the tutor `/quiz Give me a different example where I have to choose the denominator.`

</details>

## From a single page to a full course

**Keep a diagram in view**<br>
Select **Pin** and draw a box around a figure. It stays visible as you turn the page. Use **Add mask** to cover the solution, then reveal it or turn it into a flashcard. Revisit the page to find its [quick notes](docs/quick-notes.md) and cards.

**Build a guide for your exam**<br>
In **Learning Hub → Review Studio**, select files, chapters or page ranges. Pick a style and check the usage estimate before generating your guide. Follow a citation to verify a formula. In **Mistakes**, generate a variation of a question you missed and try solving it on your own.

**Fit a review into 15 minutes**<br>
Choose 15 minutes in **Review → FSRS Flashcards**. See which due cards, mistakes and existing practice questions fit and why they're in that order. A card's schedule changes only after you rate it. For a longer plan, tell the [workspace agent](docs/workspace-agent/README.md) how much time you have each day.

<details>
<summary><strong>Try the agent, coaches and skills</strong></summary>

- In **AI Assistant**, select a course, switch to **Agent** and keep **Local rules** selected. Enter “3 days, 2 hours a day starting tomorrow”. Preview the schedule, adjust the time for day two and review the changes before applying them.
- The agent can also create exercises, make flashcards and revise notes. Compare edits paragraph by paragraph and choose which ones to apply.
- Type `/` in the reading sidebar for Socratic coaching, teach-back or mistake diagnosis. See the [tutor guide](docs/tutor-iteration.md).
- Open the **Skills Manager** to browse built-in and optional community skills. Built-in skills use `skill.yaml` and prompt templates. Community skills include instructions in `SKILL.md`.

</details>

<details>
<summary><strong>Track your progress and export your work</strong></summary>

- Your [profile](docs/personal-profile.md) shows activity by course. Log time manually, turn off automatic tracking or export a progress report.
- To export a single study guide, choose **Open full view → Export**. Choose PDF, Word, Markdown or offline HTML.
- Export text cards to Anki as APKG or CSV. Review image cards in KnowStar.

</details>

## Get started

[Download KnowStar](https://github.com/zhaoxc857/Knowstar/releases/latest) for Windows x64, macOS (Apple Silicon or Intel) or Debian / Ubuntu x64.

**Before importing your first file in Lite**, download bge-m3 (about 580 MB) during onboarding or in **Settings → General**. It powers indexing and search. Choose **Skip for now** when asked for a chat model. Reading, annotations, image cards and timed review work locally.

**Before upgrading to v0.9**, [export an encrypted snapshot](docs/releases/v0.9.0.md) and keep the passphrase. Never open an upgraded database in an older version.

<details>
<summary><strong>Choose an installer and back up your workspace</strong></summary>

| System | File on the release page |
| --- | --- |
| Windows x64 | Installer ending in `-setup.exe` |
| macOS | `.dmg` with `aarch64` for Apple Silicon or `x64` for Intel |
| Debian / Ubuntu x64 | `.deb` with `amd64` |

Use `SHA256SUMS.txt` on the release page to verify the download. Lite lets you download Pandoc and Typst when you need them for export. Full, when available, includes both tools and bge-m3. Look for `-full` in the filename.

In the old app, go to **Settings → Backup & Sync → Export Encrypted Snapshot**. Save the file and passphrase, then quit. On first launch, v0.9 upgrades supported databases in place to schema v26. Legacy research projects are hidden and do not transfer automatically to another app.

</details>

<details>
<summary><strong>Open the sample lesson</strong></summary>

1. Download the [two-page probability lesson](docs/examples/conditional-probability-en.pdf) and drag it into **Learning Hub → Standalone files**. You can also import your own PDF, PPTX, DOCX, EPUB, Markdown or TXT files.
2. Once the file is ready, click **Open in reader**. Pin both circles on page 1 and turn to page 2 to compare the three denominators.
3. Close the floating diagram. Pin the table on page 2 and mask the calculation and probability in the first row. Return to page 1, work it out, then reveal the answer and click **Create cards**.

</details>

<details>
<summary><strong>Connect ChatGPT, DeepSeek or a local model</strong></summary>

Chat and study guide generation require a separate model. Choose a connection in **Settings → Models**.

| Connection | Setup |
| --- | --- |
| ChatGPT plan | Select **Continue with ChatGPT**, authorize in your browser, choose a model and click **Set as main model**. Eligible requests use your plan allowance or credits. |
| API | Select **Add provider** and enter an API key for a provider such as DeepSeek, or configure an OpenAI-compatible endpoint. Your provider's rates apply. |
| Local model | Start a server such as Ollama or LM Studio. Add a **Local model** provider and select the model you are serving. |

Check the main model under **Role assignment**. Return to the reader, select a passage and click **Ask AI Assistant**.

</details>

## Data and privacy

KnowStar stores materials, indexes, notes and study records on your computer by default. **When you use a cloud model**, the provider may receive questions, chat history, excerpts, page images or study records. Check the model, scope and estimated cost before sending. Charges may apply even when no estimate is available.

In Review Studio, image recognition sends only the page images you select. **Organize outline** uses titles and text summaries from every non-hidden page of the selected files. Both steps are optional. Check generated formulas, diagram interpretations and answers against the source.

## Development

[React UI](apps/desktop/src) · [Tauri and Rust core](apps/desktop/src-tauri/src) · [Python parsing and embeddings](sidecar) · [Learning coaches](agents) · [Skills](skills)

<details>
<summary><strong>Run from source and test changes</strong></summary>

To match [CI](.github/workflows/ci.yml), use Node.js 24, Rust 1.97.1 and Python 3.12. Install [pnpm 11.16.0](package.json), uv and the Tauri 2 build dependencies for your platform. Run these commands from the repository root.

```sh
pnpm install --frozen-lockfile
uv sync --project sidecar --frozen
```

Quit any running instance of KnowStar. Choose the block for your shell to keep development data separate from your everyday workspace.

```powershell
# Windows PowerShell
$env:KNOWSTAR_DATA_DIR = Join-Path $HOME 'KnowStar-dev'
pnpm dev
```

```sh
# macOS / Linux
KNOWSTAR_DATA_DIR="$HOME/KnowStar-dev" pnpm dev
```

Run `pnpm typecheck` and `pnpm test` for the frontend. After changing desktop commands, run `pnpm ipc:sync` and `pnpm ipc:check`. See [Contributing](CONTRIBUTING.md) for more tests and packaging instructions.

</details>

[Contributing](CONTRIBUTING.md) · [Teaching quality evaluation](docs/learning-evaluation.md) · [Release workflow](.github/workflows/release.yml)

Most linked guides are in Chinese.

---

<p align="center">
  <a href="LICENSE">AGPL-3.0-only</a>&ensp;·&ensp;<a href="LICENSE-THIRD-PARTY.md">Third-party components</a>&ensp;·&ensp;<a href="skills/community/THIRD_PARTY_NOTICES.md">Community skills</a>
</p>
