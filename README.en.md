
<h1 align="center">
  <img src="docs/brand/assets/knowstar-en.webp" width="100%" alt="KnowStar · Read the page. Try it yourself.">
</h1>

<p align="center">
  <strong>A local-first AI study app for your desktop.</strong><br>
  Keep readings, notes and exams together. Trace answers to the source, find gaps through practice and plan what to review next.
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><strong>Download</strong></a>&ensp;·&ensp;<a href="docs/examples/conditional-probability-en.pdf">Sample PDF</a>&ensp;·&ensp;<a href="#get-started">Get started</a>&ensp;·&ensp;<a href="README.md">简体中文</a>
</p>

## Explore KnowStar

Start with a single file, work through a course chapter by chapter, or combine several courses in one study plan. In the **Learning Hub**, all three share seven tools. After reading a guide, open Practice to generate questions for the same material.

**Preview → Generate → Concepts → Artifacts → Practice → Mistakes → Review**

| I want to… | What I can do |
| --- | --- |
| [Plan my day](#home-and-study-plans) | Resume reading or a quiz, prioritize weak topics before an exam and start a focus timer |
| [Organize my materials](#import-and-search) | Import folders, clip web pages, sync Obsidian notes and find source pages by keyword or meaning |
| [Take notes as I read](#reader-and-quick-notes) | Annotate, pin diagrams, mask answers and collect excerpts, screenshots and tutor replies in one note |
| [Learn a chapter](#preview-and-concepts) | Check prerequisites, generate notes, follow concept dependencies and practice recall |
| [Get help from AI](#ai-tutor-and-workspace-agent) | Check sources, try a learning coach or review changes before an agent applies them |
| [Prepare for an exam](#review-studio-and-interactive-content) | Combine chapters and page ranges into four styles of study guide, personalize a copy or build an interactive exercise |
| [Build a quiz](#question-bank-and-practice) | Import exams, adjust question types, answer with diagrams, request grading and try transfer challenges |
| [Revisit mistakes](#mistakes-and-spaced-review) | Capture problems from photos, diagnose errors, try variants, review FSRS cards and explore the mastery graph |
| [Track my progress](#progress-and-personalization) | Explore activity by course, compare reports and customize reminders, widgets and wallpapers |
| [Configure AI](#models-and-skills) | Connect ChatGPT, APIs or local models, assign roles, combine skills and set budgets |
| [Take my work with me](#export-and-backup) | Export guides, cards and maps, use Anki and Obsidian, or move an entire workspace |

## Home and study plans

**Home** remembers your last page or scroll position, along with your quiz order and current question. Before an exam, a recommendation can point to a specific mistake or topic to revisit and explain how your recent answers affected its priority.

In **Learning Hub → Study plans**, select materials across courses, add a goal and set a deadline. Start with a **7-Day Exam Sprint**, choose the 14-day **Chapter-by-Chapter Mastery** template or set your own schedule. KnowStar considers prerequisites and mastery when assigning reading, practice, corrections and reviews to each day. Open a task to start working and check it off when you finish.

Two controls in **Schedule** let you adjust the plan.

- **Course study mode.** Use **Follow class** to track the current chapter or physical page. Switch to **Free exploration** or **Goal-based study** to study independently or set an exam date and target.
- **Daily budget and exam goals.** Divide your available minutes among courses, lock allocations and drag an activity to another day. Check for overlaps and time conflicts before publishing.

The **Pomodoro timer** supports focus sessions and short breaks. Pause or resume it, or keep the countdown visible in a floating window while you read.

## Import and search

- **Courses and standalone files.** Drop in PDFs, PPTX, DOCX, EPUB, Markdown, TXT or a whole folder. Read and practice from a single file, then turn it into a course or move it to an existing one. LibreOffice can convert legacy PPT and DOC files.
- **Batch processing.** KnowStar extracts text and outlines and builds a local index. Switch screens while the queue runs and retry individual failures. Use system OCR for scans, opt into a vision model for diagrams and formulas, or ask AI to organize the outline after import.
- **Quick clips.** Paste Markdown, class notes or a public HTTPS link. Select notes in a local Obsidian vault and sync only changed files to refresh the existing index.
- **Global search.** Press <kbd>Ctrl</kbd> / <kbd>⌘</kbd> + <kbd>K</kbd> to find passages, notes, mistakes, generated documents, skills and commands. Open matching passages at their source page. The reader can sort results by page or relevance.

## Reader and quick notes

**Keep the diagram in view.** In a PDF, switch between scrolling and single pages, fit to width, search the text or add bookmarks. Highlight, draw arrows and shapes, write comments, search annotations by page and restore drafts. Pin a region of a PDF or slide to keep a formula, circuit or table visible across pages. Cover the answers, reveal them one by one and make an image card for each mask.

**Keep the source with the note.** Press <kbd>Ctrl</kbd> / <kbd>⌘</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd> in the reader to open [Quick Notes](docs/quick-notes.md). Float or dock the editor and collect selected passages, page references, cropped figures and tutor replies. Edit Markdown and equations, then mask bold text, highlights and formulas in the preview for a self-test.

- Open the current page’s links to revisit related notes, cards and mistakes.
- In **Learning Hub → My Notes**, search across files, filter notes, follow citations back to the page or recover a deleted note from the trash.

<details>
<summary>Try pinning, masking and asking a question with the two-page sample</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/assets/reader-en-dark.png">
  <img src="docs/brand/assets/reader-en.png" width="100%" alt="A probability lesson alongside a tutor explaining how the denominator changes when you switch clubs. The answer cites page 1.">
</picture>

Drop the [probability lesson](docs/examples/conditional-probability-en.pdf) into **Standalone files**. Pin the two circles on page 1 and compare the denominators on [page 2](docs/examples/conditional-probability-en.pdf#page=2). Pin the table, hide its answers and work one out. With a model connected, select the reasoning and ask `/quiz Give me a new scenario where I have to choose the denominator`. The conversation shown above is illustrative.

</details>

## Preview and concepts

1. **Preview** generates a reading guide with objectives, an outline and page references. Take a diagnostic quiz. Once you extract concepts and dependencies in **Generate**, Prerequisite Readiness distinguishes untested concepts from ones that need work. Request a review of missing prerequisites or an explanation of a specific point.
2. **Generate** lets you search for chapters by title and select several at once. Generate lecture notes or extract concepts and dependencies. Set the language, level of detail, title and extra instructions, such as which derivation to expand.
3. **Concepts** lets you search by title, summary or tag. Check difficulty, importance, prerequisites and source passages before practicing a specific concept.
4. **Artifacts** includes outlines and local checklists. In **Recall**, state a conclusion, its conditions and the key steps from memory. Check the text, then mark it as recalled or try again later. Self-assessment leaves your grades unchanged.

## AI tutor and workspace agent

Ask the **Contextual AI Tutor** about a passage in the reader or start a chat in **AI Assistant**. Set the scope to the whole workspace, a course, a study plan or a single file. Follow citations in a reply to check the original passage and page.

| Command | What to ask for |
| --- | --- |
| `/hint` · `/check` | Get just the next step or find the first problem in your reasoning |
| `/quiz` · `/plan` | Try a question or get study advice. A suggested plan leaves your schedule unchanged |
| `/socratic` | Work through a derivation with guided questions, increasingly specific hints and help with a single step |
| `/teach` | Explain a concept in your own words, give an example and let the Feynman coach check for gaps against the textbook |
| `/diagnose` | Trace a mistake to the rule you misapplied and test your correction on a related problem |
| `/model` · `/smart` | Change the model for this conversation or toggle automatic skill selection |

Coaches can stick to source material or explore analogies. Review, edit, pin or clear agent memories for a course or the whole workspace. Press Enter while a reply is streaming to queue a follow-up. You can pause and edit the queue. It clears when the app closes. [Tutor and coach guide](docs/tutor-iteration.md)

### Let the agent update your workspace

Choose a course in **AI Assistant** and switch to **Agent**. Local rules handle common scheduling requests, and a form lets you adjust individual entries. For model-assisted tasks, check the scope and estimated usage before sending.

- **Schedule study time.** Ask for three days starting tomorrow with up to two hours each. Reduce the second day by 30 minutes on the same proposal. Refresh the preview, review daily totals and conflicts, then apply it.
- **Create notes, questions and flashcards.** Add a single item or compare revisions paragraph by paragraph. Apply selected changes while keeping note citations. You can also inspect study records, link a mistake or start a study guide.
- **Track changes.** Find pending approvals in the task center and open results from receipts. Preview undo when available. Existing answers or version conflicts can prevent a rollback. [Workspace agent guide](docs/workspace-agent/README.md)

## Review Studio and interactive content

In **Learning Hub → Review Studio**, start a new workspace or choose an existing course. Combine a textbook and several slide decks into one guide with links to their source pages.

| Guide style | When to use it |
| --- | --- |
| Beginner’s crash course | Start with prerequisites and examples, then work through derivations |
| Layered study guide | Read the main result first, then explore the reasoning, conditions and extensions |
| Exam question strategies | Recognize problem types, follow solution steps and identify where marks are awarded |
| Exam cram guide | Look up formulas, their conditions and common pitfalls before the exam |

- **Pages & styles.** Select files, chapters or physical page ranges. Check missing text, flagged figures, the model and estimated cost. Reuse previous analysis, recognize selected pages or organize the outline. For PDF pages with a preview, high-detail recognition sends the full page and four close-ups. This helps with dense tables and circuits and uses more tokens.
- **Page corrections.** Compare recognized equations, tables and uncertain text with the original image. Save corrections locally for future guides. The source file and existing guides stay unchanged.
- **Chapters & skills.** Review skill recommendations based on weak topics and mistakes. Focus on derivations, common errors or organizing notes for Obsidian.
- **General and personal versions.** The general guide uses only the selected materials. For a separate personal edition, choose whether to include mistakes, notes, mastery and past answers. Only records attributable to fully selected chapters are eligible. The general edition stays available.
- **Practice as you read.** Answer embedded questions, check hints and grading criteria, then return for a retest. For supported guides, resume generation from the task center or rewrite one unit as a new revision. **Review → Cram Sheet** creates a separate quick reference for key points and formulas.

Open **Interactive Studio** from **Artifacts**. Choose from eight templates covering flashcards, quizzes, concept relationships, timelines, step-by-step derivations, parameter exploration, comparison matrices and mind maps. You can also write HTML, preview it in a sandbox, save a reusable template and ask AI to fix runtime errors.

## Question bank and practice

- **Build a set.** Use the question bank, import an exam or generate questions for selected concepts. Within a course, choose existing materials or a local PDF, DOCX, PPTX, Markdown or TXT exam. Filter by difficulty, type, source and concept.
- **Tune the questions.** Choose from three difficulty levels and six formats covering single choice, multiple selections, fill-in, short answer, calculation and proof. Let KnowStar detect the subject or select a preset for math and science, engineering, humanities, social sciences or medicine and life sciences. Adjust type weights and the skills being tested.
- **Answer and grade.** Work with diagrams, jump through the answer sheet and resume saved drafts. Use automatic scoring, self-assessment or request an estimate for AI grading of selected responses. **Study strategy** compares first attempts with recent answers and can fill in suggested topics and question counts.
- **Transfer challenge.** Apply weak concepts to a case spanning chapters, find a flaw in a derivation or defend why a method works under new conditions in a Feynman-style discussion.

## Mistakes and spaced review

**Mistakes** collects missed questions and accepts photos with OCR. Link a concept and add a reflection. Analyze one mistake or a batch for gaps in understanding, misreading, calculation slips, unfamiliar methods or missing knowledge. In the in-depth diagnosis workflow, state the underlying rule and pass a related variant to resolve the mistake. Spaced retests use existing questions first and estimate the cost of new ones separately.

**Mastery stages** distinguish reading, a correct answer with help, first independent success, transfer across question types and a successful spaced retest. Inspect the attempts behind a stage to choose what to practice next.

**FSRS Flashcards** can come from selected text, masked images or generated review sets. Press Space to flip and 1–4 to rate recall. Start a **Review sprint** for 15 or 30 minutes, or set your own duration from 1 to 180 minutes. The queue combines due cards, open mistakes and available auto-gradable variants. See why each item was chosen, how long it may take and what was deferred. Skipping or revealing an answer leaves the card schedule unchanged. [Review sessions and image cards](docs/learning-tools.md)

The **Mastery Knowledge Graph** colors nodes using accuracy, memory stability and recent mistakes. Open a node to see its prerequisites, dependent concepts, due cards and unresolved mistakes, then start focused practice.

## Progress and personalization

- **Me → Profile.** Filter time and activity by year or course. Select a day on the heatmap to reopen its records. Log time manually, pause tracking or turn it off. Overlapping time counts once.
- **Study reports.** Compare a week, month, year or custom period with the preceding period and track weekly goals and achievements. [Activity and reports](docs/personal-profile.md)
- **Reminders.** Set a daily cap and enable morning, evening, due review or upcoming exam reminders. These are off by default and checked while the app window is visible.
- **Appearance and layout.** Use a simple home screen or arrange your own widgets. Customize navigation, light and dark themes, accents, blur and transparency. Options include high contrast, reduced transparency, local images and video wallpapers. KnowStar can also scan local Wallpaper Engine assets and use covers for scenes and web wallpapers.

## Models and skills

In **Settings → Models**, assign separate models for general use, reasoning, vision and fast tasks. Set interface and output languages independently. Monthly budget protection can stop new requests at an estimated limit. Agent tasks also support per-request cost and token caps and a daily token limit. In the task center, check progress, approve or cancel work and retry failed steps. Resending a request may incur another charge.

Open the **Skills Manager** in **Extensions → Skills**. Inspect prompts, steps and supported workflows for [14 built-in skills](skills/builtin) and [5 optional community skills](skills/community), which start disabled. Built-in skills use `skill.yaml` and prompt templates. Duplicate and edit a skill, create one, import `SKILL.md`, a `.ksskill` package or a folder, or export and back up skills in bulk. Supported generation forms can combine up to four add-ons, such as Mermaid diagrams and Obsidian formatting.

## Export and backup

| Work | Export options |
| --- | --- |
| Study guides and lecture notes | Export the current guide or combine all general and personal editions in Review Studio. Choose Markdown, a ZIP with images, Word, PDF or standalone HTML. Question cards travel with the document. Answer progress stays in the app |
| Obsidian | Push to a local vault with YAML, image attachments and embedded wiki links. Update existing documents on a later push |
| Mistakes and flashcards | Export filtered problems with explanations and references. Anki accepts text cards in APKG or UTF-8 CSV. Review image cards inside KnowStar |
| Knowledge graph | Markmap HTML, XMind or OPML |
| Reports and records | Reports as HTML or PNG, activity records as CSV or JSON |

Use **Settings → Backup & Sync** to export an encrypted `.ksbackup` snapshot, optionally including wallpapers. Manually upload or pull snapshots over WebDAV or S3-compatible storage. Snapshots cover the entire workspace. Changes from two devices cannot merge in real time. Decrypt and verify a snapshot before restoring it. The app saves a safety copy before replacing the workspace.

Word export requires Pandoc. PDF export also needs Typst or XeLaTeX. Check or download export tools in **Settings → General**. Install XeLaTeX separately if you want to use it.

## Get started

[Download KnowStar](https://github.com/zhaoxc857/Knowstar/releases/latest) for Windows x64, macOS (Apple Silicon or Intel) or Debian / Ubuntu x64.

1. **Set up search.** On Lite, download bge-m3 (about 580 MB) during onboarding or in **Settings → General** for indexing and offline search. You can skip the chat model.
2. **Import a file.** Drag the [sample lesson](docs/examples/conditional-probability-en.pdf) into **Learning Hub → Standalone files**. Once processed, you can read, annotate, make image cards and run timed reviews locally.
3. **Enable AI when you need it.** Set a main model in **Settings → Models**. Select text to ask a question. For a guide to that standalone file, open its **Review → Cram Sheet → Generate Study Guide**.

**Before upgrading**, [export an encrypted snapshot](docs/releases/v0.9.0.md) and keep the passphrase. Never open an upgraded database in an older version.

<details>
<summary><strong>Choose an installer and back up your workspace</strong></summary>

| System | File on the release page |
| --- | --- |
| Windows x64 | Installer ending in `-setup.exe` |
| macOS | `.dmg` with `aarch64` for Apple Silicon or `x64` for Intel |
| Debian / Ubuntu x64 | `.deb` with `amd64` |

Use `SHA256SUMS.txt` on the release page to verify the download. Lite lets you download Pandoc and Typst when you need them for export. Full, when available, includes both tools and bge-m3. Look for `-full` in the filename.

In the old app, go to **Settings → Backup & Sync → Export Encrypted Snapshot**. Save the file and passphrase, then quit. On first launch, v0.9 upgrades supported databases in place to schema v26. Legacy research projects are hidden and do not transfer automatically to another app.

Check for updates in **Settings → About**. Builds with signed in-app updates can install them there. Other builds link to the release page for a manual download.

</details>

<details>
<summary><strong>Connect ChatGPT, DeepSeek or a local model</strong></summary>

Chat and study guide generation require a separate model. Choose a connection in **Settings → Models**.

| Connection | Setup |
| --- | --- |
| ChatGPT plan | Select **Continue with ChatGPT**, authorize in your browser, choose a model and click **Set as main model**. Eligible requests use your plan allowance or credits. |
| API | Select **Add provider** and enter an API key for a provider such as DeepSeek, Anthropic or Gemini, or configure an OpenAI-compatible endpoint. Your provider's rates apply. |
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
