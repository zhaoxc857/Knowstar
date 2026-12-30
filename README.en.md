
<h1 align="center">
  <img src="docs/brand/assets/knowstar-en.webp" width="100%" alt="KnowStar · Read the page. Try it yourself.">
</h1>

<p align="center">
  <strong>A local-first AI study app for your desktop.</strong><br>
  Ask questions as you read, build a study guide and plan your review around the topics you miss.
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><strong>Download</strong></a>&ensp;·&ensp;<a href="#get-started">Setup</a>&ensp;·&ensp;<a href="docs/examples/conditional-probability-en.pdf">Sample</a>&ensp;·&ensp;<a href="README.md">简体中文</a>
</p>

<p align="center">
  <a href="#reader-and-quick-notes">Read</a>&ensp;<a href="#home-and-study-plans">Plan</a>&ensp;<a href="#ai-tutor-and-workspace-agent">Tutor</a>&ensp;<a href="#review-studio-and-interactive-content">Guides</a>&ensp;<a href="#practice-and-spaced-review">Practice</a>&ensp;<a href="#mastery-knowledge-graph">Graph</a>&ensp;<a href="#progress-and-tools">Tools</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/assets/reader-en-dark.png">
  <img src="docs/brand/assets/reader-en.png" width="100%" alt="A probability lesson alongside a tutor explaining how the denominator changes when you switch clubs. The answer cites page 1.">
</picture>

<p align="center"><sub>Reader and Contextual AI Tutor · KnowStar screenshots use sample course material, conversations, answers and mastery scores.</sub></p>

## Reader and quick notes

**Keep a figure in view while you turn the page.** Pin a formula, circuit diagram or table from a PDF or slide. Cover the answers, reveal them one at a time and turn each mask into an image card.

<details>
<summary><strong>Import and search</strong> · OCR, web clips and Obsidian</summary>

- Drop PDFs, PPTX, DOCX, EPUB, Markdown, TXT or a whole folder into the Learning Hub. LibreOffice can convert older PPT and DOC files. Turn a standalone file into a course or move it into one. Within a course, narrow the scope to a single file or switch back to the full course.
- KnowStar extracts text and outlines and builds a local index. It reuses duplicate materials within a course and checks for cached results across courses. Follow the queue while working elsewhere and retry individual files. Use system OCR for scans, optional vision for figures or AI to organize an outline.
- Clip notes, Markdown or public HTTPS pages. Sync changed notes from a local Obsidian vault to update the index.
- Press <kbd>Ctrl / ⌘</kbd> + <kbd>K</kbd> to search passages by text or meaning, notes, mistakes, documents and skills. Jump to a source page, paste a URL to clip it, open the task queue or switch themes, layouts and navigation.

</details>

<details>
<summary><strong>Reading and annotations</strong> · Speaker notes, page links and self-tests</summary>

- Scroll through a PDF or view one page at a time. Find text, highlight and bookmark pages. For PPTX, use slide thumbnails and read speaker notes. Draw, add arrows, shapes and comments, search annotations by page or recover drafts.
- Press <kbd>Ctrl / ⌘</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd> for [Quick Notes](docs/quick-notes.md). Float or dock the editor. Insert excerpts, page references, cropped images and tutor replies. Notes autosave and support Markdown and equations. Mask bold text, highlights and formulas in the preview.
- Revisit notes, cards and mistakes linked to the current page. In **My Notes**, search and filter across materials or recover a deleted note. Export a note as Markdown or as a ZIP with its screenshots.

</details>

## Home and study plans

Return to your last page, scroll position or unfinished question. When an exam is approaching, Home uses recent answers and open mistakes to suggest a topic to revisit and explains why.

<img src="docs/brand/assets/modes-en.webp" width="100%" alt="Follow class by chapter or page, choose what to learn in Free exploration, or plan around an exam date with Goal-based study.">

<details>
<summary><strong>Plan across courses</strong> · Study modes, time budgets and conflicts</summary>

- In **Learning Hub → Study plans**, select materials across courses. Start a 7-Day Exam Sprint, try the 14-day Chapter-by-Chapter Mastery template or set a deadline. The standard scheduler defaults to seven days and covers up to 90. It uses prerequisites and mastery when available and can schedule directly from materials.
- In **Schedule → Course study mode**, follow the current chapter or page, or set an exam date and aim for coverage, a pass or a high score. Free exploration pauses automatic scheduling and reminders for that course while keeping tasks and progress.
- In **Daily budget and exam goals**, allocate minutes across courses, lock time, drag an activity to a different day and inspect conflicts before publishing. Open tasks from the daily list and check them off as you finish.

</details>

<details>
<summary><strong>From preview to recall</strong> · Prerequisites, concepts and lecture notes</summary>

Files, courses and plans share seven tools. Preview, Generate, Concepts and Artifacts sit alongside Practice, Mistakes and Review.

1. **Preview.** Read a guide with page references and take a diagnostic quiz. After extracting concepts and dependencies, check prerequisite readiness. Separate untested concepts from ones needing work and request a report or a focused explanation.
2. **Generate.** Search and select chapters. Extract concepts or generate lecture notes. Set language, depth, title and extra instructions, such as a derivation to expand.
3. **Concepts.** Search titles, summaries and tags. Check difficulty, importance, prerequisites and original passages. Find notes from the same page or start a Feynman teach-back or transfer discussion.
4. **Artifacts.** Navigate an outline and tick off checklist items. In Recall, state the conclusion, conditions and steps from memory. Check the text and mark the section as recalled or try again later. Self-ratings leave grades unchanged.

</details>

## AI tutor and workspace agent

Select a passage and use `/hint` for just the next step or `/check` for the first gap in your reasoning. To add a plan to your schedule, switch to **Agent** in AI Assistant. Review the proposal before applying it.

<details>
<summary><strong>Commands and coaches</strong> · Guided questions, teach-back and diagnosis</summary>

| Command | What it does |
| --- | --- |
| `/quiz` · `/plan` | Ask for one question or study advice. A suggestion leaves your calendar unchanged |
| `/socratic` | Get increasingly specific hints and ask for help on just the step where you got stuck |
| `/teach` | Explain a concept and give an example. The coach checks your explanation against the textbook |
| `/diagnose` | Identify a misapplied rule and pass a related variant to complete the diagnosis |
| `/model` · `/smart` | Change models for this conversation or toggle automatic skill selection |

- Choose the entire workspace, a course, a plan or a single file. In regular Q&A, press ↑ in an empty input to recall a question. While a reply streams, press Enter to queue another question or Esc to stop. You can pause and edit the queue. It clears on exit.
- Search and rename conversations or filter by scope and mode. Coaches can stick to the source or explore analogies. Inspect, edit, pin or clear global and course memories. [Coach guide](docs/tutor-iteration.md)

</details>

<details>
<summary><strong>Workspace agent</strong> · Scheduling, note revisions, questions, cards and undo</summary>

- **Plan.** Choose a course and keep Local rules selected. Schedule up to two hours a day for three days starting tomorrow. Reduce day two by 30 minutes on the proposal and refresh the preview to check conflicts. Use the form for precise edits or reply with daily availability when asked. With the same conversation, scope, role and model, a request may include up to three eligible rounds of requests, clarifications and pending plan summaries from the last 24 hours.
- **Edit.** Compare notes paragraph by paragraph and accept selected edits while keeping citations. Add individual notes, questions or flashcards, link mistakes, inspect study records or start a guide.
- **Check results.** Find pending approvals in the task center and open results from receipts. Preview undo when available. Saved answers or conflicting versions can block a rollback. Deleting a conversation keeps its outputs and receipts. [Workspace agent guide](docs/workspace-agent/README.md)

</details>

## Review Studio and interactive content

**Mix four styles in one guide.** In **Learning Hub → Review Studio**, choose a course or start a new workspace. Get worked examples for unfamiliar chapters and a quick formula reference for familiar ones. You can assign a different style to any selected page range.

<a href="docs/brand/assets/review-studio-en.webp"><img src="docs/brand/assets/review-studio-en.webp" width="100%" alt="A conditional probability guide in Review Studio compares three sample spaces and includes page citations, a recall prompt and a checklist."></a>

<details>
<summary><strong>Guide styles and generation</strong> · Manual chapters, page corrections, personal editions and revisions</summary>

<img src="docs/brand/assets/styles-en.webp" width="100%" alt="Beginner’s crash course for examples, Layered study guide for theory, Exam question strategies for solution steps and Exam cram guide for formulas and pitfalls.">

- **Pages & styles.** Choose files, chapters or physical page ranges. Create a chapter from a title and a first and last page. Review gaps, model, usage and cost. Reuse analysis or recognize selected pages. For previewable PDF pages, high-detail recognition sends a full page and four close-ups, increasing usage.
- **Chapters & skills.** Select recommended skills based on weak topics and mistakes. Focus on derivations, pitfalls or Obsidian notes. Compare recognized text, formulas and tables with page images. Local corrections affect future guides only.
- **General and personal editions.** General guides use the materials alone. For a personal edition, grant access separately to mistakes, notes, mastery and answers. Only records tied to fully selected chapters qualify. Where supported, append a personal edition with the original ranges and styles while keeping the general one.
- **Read and revise.** Follow citations, answer embedded questions and inspect hints or grading criteria. Resume eligible tasks or rewrite a single unit as a new revision. **Review → Cram Sheet** gives you a separate quick reference.

</details>

<details>
<summary><strong>Interactive Studio</strong> · Eight templates, custom HTML and sandbox previews</summary>

Open **Artifacts** to build flashcards, quizzes, concept maps, timelines, step-by-step derivations, parameter explorers, comparison matrices or mind maps. Write your own HTML, preview it, request AI help with runtime errors and save a reusable template. Export each interactive item as its own HTML file. Combined exports and direct Obsidian push support regular documents only.

</details>

## Practice and spaced review

In **Practice**, use the answer sheet to jump between questions. Drafts save locally. Here the example from the study guide becomes a multiple-choice question. Select **Socratic Hint** if you get stuck.

<a href="docs/brand/assets/practice-en.webp"><img src="docs/brand/assets/practice-en.webp" width="100%" alt="The Practice answer sheet shows question 7 with option B selected, a locally saved draft and the Socratic Hint button."></a>

<details>
<summary><strong>Question bank and grading</strong> · Import exams, adjust difficulty and test transfer</summary>

- **Import exams.** Use existing materials or, within a course, a PDF, DOCX, PPTX, Markdown or TXT file. KnowStar looks for original answers and grading criteria first. Check any missing answers or scoring points that the model infers.
- **Study strategy.** Compare first attempts with recent results. Start matching questions immediately or carry the suggested concepts, difficulty and count into the generator.
- **Build a set.** Filter by difficulty, question type, source or concept. Generate three difficulty levels across single choice, multi-select, fill-in, short answer, calculation and proof. Let KnowStar detect the subject or choose math and science, engineering, humanities, social science or medicine and life sciences. Adjust the mix of formats and skills tested.
- **Answer.** Work with figures, jump through the answer sheet and resume drafts. Use numbers or A–F for choices, arrows to navigate and Ctrl / ⌘ + Enter to submit a written answer with formula preview. Request Socratic hints. Opening a linked source before answering a supported AI question counts as help.
- **Grade and transfer.** Use automatic scoring, self-assessment or a cost estimate for AI grading of selected responses. Transfer challenges cover cases spanning chapters, flawed derivations and Feynman-style defenses of a solution.

</details>

<details>
<summary><strong>Mistakes and retests</strong> · Photo capture, diagnosis, variants and mastery stages</summary>

<img src="docs/brand/assets/stages-en.webp" width="100%" alt="Suggested next steps after reading, answering with help, solving independently, transferring across formats and passing a spaced retest.">

- Incorrect answers enter **Mistakes** automatically. You can also import a photo with OCR, link a concept and record a reflection. Analyze one mistake or a batch for conceptual errors, misreading, calculation slips, unfamiliar methods and missing knowledge. Test your correction with a variant.
- Start a **Spaced retest** from a concept in the question bank or a linked mistake. Use 1–20 questions per batch, stick to existing questions, estimate the cost of filling any gaps or resume an unfinished batch. The current mastery rule requires another independent success on a new question at least 72 hours after the first.
- Select **View answers** under a mastery stage to see the original questions, answers, timestamps and scores.

</details>

<details>
<summary><strong>FSRS Flashcards and review sprints</strong> · Text cards, image masks and timed sessions</summary>

- Create cards from selected text or generate review sets. On text cards, press Space to flip and 1–4 to rate. On image cards, write your answer before revealing the mask. Compare it with the stored text, check the first attempt and independent match count or return to the source.
- Choose 15 or 30 minutes or set a duration from 1 to 180 minutes. Mix due cards, open mistakes and existing auto-gradable variants. Check priorities, estimated times and deferred items. Skipping or revealing an answer leaves the schedule unchanged. [Review rules](docs/learning-tools.md)

</details>

## Mastery Knowledge Graph

In **Review → Knowledge Graph**, select a concept to see its prerequisites, related topics and counts of attempts, mistakes and due cards. Here, conditional probability leads to Bayes’ rule and total probability. Node colors reflect accuracy, memory stability and recent mistakes. Choose **Practice this topic** to start a focused set.

<a href="docs/brand/assets/knowledge-graph-en.webp"><img src="docs/brand/assets/knowledge-graph-en.webp" width="100%" alt="The dark Knowledge Graph highlights the prerequisites and dependent concepts for conditional probability, with attempts, mistakes, due cards and focused practice in the sidebar."></a>

## Progress and tools

Open **Me → Profile** to explore the activity heatmap by year or course. Pick a day to revisit its records. Compare a week, month, year or custom period with the previous period and track goals and achievements.

<details>
<summary><strong>Focus and personalization</strong> · Timer, activity tracking, reminders and wallpapers</summary>

- **Pomodoro.** Choose 15, 25 or 45 minutes. Pause, take a short break or open a floating timer. Check off a task after a session and see daily focus time and streaks.
- **Activity.** Log time manually, set a reporting time zone and idle timeout or disable collection. Overlapping time counts once. Import time-stamped historical activities without duplicating entries or guessing missing durations. [Study reports](docs/personal-profile.md)
- **Reminders.** Set a daily limit for morning, evening, due review and upcoming exam reminders. These are off by default and checked while the app window is visible.
- **Appearance.** Choose a simple home screen or customize widgets and navigation. Adjust themes, accent color, blur, transparency and contrast. Use local images or videos or scan Wallpaper Engine assets. Web and scene wallpapers use covers.

</details>

<details>
<summary><strong>Models and skills</strong> · Role assignment, budgets, fallback models and Skills Manager</summary>

- **Models.** Choose models for general, reasoning, vision and fast tasks. Set interface and output languages independently. Access ChatGPT plan usage, DeepSeek balance, daily cost estimates, the local ONNX backend and reranker status.
- **Costs and retries.** Stop new requests at an estimated monthly limit. Models served on loopback addresses are exempt. Agent tasks also support per-request cost and token caps and a daily token limit. Approve, cancel, resume or retry eligible steps in the task center. Resending can incur another charge.
- **Fallback models.** Task agents may switch before the first output on rate limits, network failures or server errors. Regular chats, direct generation and ChatGPT plans are excluded.
- **Extensions → Skills.** Inspect prompts, steps and `skill.yaml` for [14 built-in skills](skills/builtin) or enable [5 optional community skills](skills/community) in bulk. Create, copy, export and back up skills. Import `SKILL.md`, `.ksskill` or folders. Recognized scripts are skipped. Supported forms can combine up to four add-ons, such as Mermaid diagrams and Obsidian formatting.

</details>

<details>
<summary><strong>Export and backup</strong> · PDF, Word, offline HTML, Anki, Obsidian and encrypted snapshots</summary>

| Work | Formats and limits |
| --- | --- |
| Guides | Export the current guide or combine all general and personal editions. Choose Markdown, ZIP with images, Word, PDF or standalone HTML. Regular offline guides keep the outline, search, themes and image zoom. Answer progress stays in the app |
| Obsidian | Push to a local vault with YAML, image attachments and embedded wiki links. Update existing documents on a later push |
| Mistakes and flashcards | Export filtered problems with explanations and citations. Anki supports text cards in APKG and UTF-8 CSV. Review image cards in KnowStar |
| Knowledge graph | Markmap HTML, XMind or OPML |
| Reports and records | Reports as HTML or PNG, activity records as CSV or JSON |

In **Settings → Backup & Sync**, export an encrypted `.ksbackup` snapshot, optionally including wallpapers. Manually upload or pull whole snapshots via WebDAV or S3-compatible storage. Changes cannot merge in real time. Decrypt and verify before restoring. The app saves a safety copy before replacing the workspace.

</details>

## Get started

[Download KnowStar](https://github.com/zhaoxc857/Knowstar/releases/latest) · Windows x64 / macOS (Apple Silicon or Intel) / Debian or Ubuntu x64

1. Try two built-in questions during onboarding. In Lite, download bge-m3 (about 580 MB) there or under **Settings → General** for indexing and offline search.
2. Drag the [sample lesson](docs/examples/conditional-probability-en.pdf) into **Learning Hub → Standalone files**. Pin the diagram on page 1 and hide the answers on [page 2](docs/examples/conditional-probability-en.pdf#page=2) to try it yourself. Reading, annotations and image cards work locally.
3. Connect a main model for chat and guide generation. For one file, open **Review → Cram Sheet → Generate Study Guide**.

<details>
<summary><strong>Connect ChatGPT, a cloud API or a local model</strong></summary>

Choose a connection in **Settings → Models** and check the main model under **Role assignment**.

- **ChatGPT plan.** Click **Continue with ChatGPT**, authorize in your browser and set a model as the main one. Eligible requests use plan allowances or credits.
- **API.** Add a provider such as DeepSeek, Anthropic or Gemini and enter an API key, or use an OpenAI-compatible endpoint. Provider rates apply.
- **Local model.** Start Ollama, LM Studio or another local server. Add a local provider and select a running model.

</details>

<details>
<summary><strong>Installers, export dependencies and backups before updates</strong></summary>

- On Windows, choose `-setup.exe`. For macOS, choose an `aarch64` or `x64` DMG. For Debian or Ubuntu, use the `amd64` DEB. Verify downloads with `SHA256SUMS.txt`.
- Word export requires Pandoc. PDF also needs Typst or XeLaTeX. On Lite, download Pandoc and Typst in **Settings → General**. Full packages, when available, include both and bge-m3. Install XeLaTeX separately.
- Export diagnostics from **Settings → General**. In **Settings → About**, test the parsing engine or check for updates. When an update is available, you can create and verify a snapshot. Builds with signed in-app updates support installation there. Other builds link to the release page.
- [Upgrading to v0.9](docs/releases/v0.9.0.md) migrates supported older databases to schema v26. Legacy research projects are hidden and do not transfer automatically. Keep the old installer and your passphrase. Never open the upgraded database in an older build.

</details>

**Data and privacy.** Materials, indexes, notes and activity stay local by default. A cloud provider may receive chat history, excerpts, page images or selected records. Optional recognition sends only the page images you choose. Optional outline organization uses titles and summaries from every visible page of selected files. Check scope and cost first. Charges may apply even without an estimate.

Verify AI-generated formulas and answers against the source. **Before upgrading, save an encrypted snapshot and its passphrase.**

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
