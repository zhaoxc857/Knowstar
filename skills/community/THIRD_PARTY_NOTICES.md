# Third-Party Community Skills Notices

KnowStar is licensed under **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)** (see repository root `LICENSE`).

This directory bundles 12 curated, opt-in (default `enabled = false`) community agent skills from canonical upstream GitHub repositories. Each `skills/community/<name>/SKILL.md` file is stored **byte-for-byte verbatim** from the pinned 40-character commit SHA listed below. All 12 skills carry **MIT** or **Apache-2.0** licenses verified compatible with `AGPL-3.0-only` on **2026-12-05 UTC** (GitHub star counts are snapshots verified on `2026-12-05`).

---

## Apache License 2.0 §4(b) Modification / Wrapper Notice

The vendored upstream `SKILL.md` files themselves are **unmodified**. When KnowStar seeds and compiles community skills into its internal MiniJinja prompt pipeline (`apps/desktop/src-tauri/src/skills/loader.rs` and `apps/desktop/src-tauri/src/skills/community.rs`), KnowStar wraps the extracted instruction body at runtime with:

1. A concise `KnowStar Runtime Adaptation:` preamble instructing pure RAG prompt mode (disabling shell/Bash execution, disk file writes, local Python/CLI helper scripts, and outbound external API calls).
   - For `markdown-mermaid-writing` (`Apache-2.0`): disables optional `mmdc` CLI / Chromium export commands and relative `references/diagrams/*.md` file reads, emitting fenced ` ```mermaid ` blocks directly.
   - For `discernment-nudge` (`Apache-2.0`): overrides the passive auto-skip carve-out for purely educational explanations when the learner explicitly opts into the skill inside KnowStar.
2. Prompt delimiter neutralization (`<!-- KS_SYSTEM -->` / `<!-- KS_USER -->`) and MiniJinja `{% raw %}...{% endraw %}` endraw escaping.
3. Standard KnowStar output, language (`out_lang`), math delimiter (`$...$` / `$$...$$`), and verbatim citation (`[[cite:<chunkId>|p.<page>]]`) rules.

The full text of the Apache License, Version 2.0 (copied verbatim from `anthropics/skills/skills/discernment-nudge/LICENSE.txt` at commit `c82f95bc9d46711013adb11f692bcd915f559ce0`, 11,345 bytes) is included alongside this file at [`LICENSE-APACHE-2.0.txt`](./LICENSE-APACHE-2.0.txt).

---

## Bundled Community Skills Provenance & Attribution

| # | KnowStar Slug | Upstream Repo (`branch`) | Stars (`2026-12-05`) | License (SPDX) | Pinned Commit SHA | Upstream Path | Copyright / Author Notice | Verbatim `SKILL.md` Bytes & SHA-256 |
|---:|---|---|---:|---|---|---|---|---|
| 1 | `community.obsidian-markdown` | [obsidianmd/obsidian-skills](https://github.com/obsidianmd/obsidian-skills) (`main`) | 56,284 | `MIT` | `9c9560a870fd490b0e1a847f2c8401a50e2d931d` | `plugins/obsidian/skills/obsidian-markdown/SKILL.md` | Copyright (c) 2026 Steph Ango (`@kepano`) | 6,120 B — `f1c4ff5257d3f9743af797d755cabeef129f553704d5ff67ebf1239f9569f081` |
| 2 | `community.humanizer` | [blader/humanizer](https://github.com/blader/humanizer) (`main`) | 77,165 | `MIT` | `a32f24407364c74c812b43c15926d638bee1e072` | `SKILL.md` | Copyright (c) 2025 Siqi Chen (v4.0.0) | 33,628 B — `3013910ef5433dab12f0d2b86d9cf9e3421a253ef986518a68ef07aa29629bdc` |
| 3 | `community.humanizer-zh` | [op7418/Humanizer-zh](https://github.com/op7418/Humanizer-zh) (`main`) | 24,386 | `MIT` | `f4518a8eab97b8bfebc66a89d34320a89bef6930` | `SKILL.md` | Copyright (c) 2026 歸藏 (`@op7418`) | 20,527 B — `95627fd4437d886f98032ccc62d79136e6310f1fc04e354bb86431795ff206df` |
| 4 | `community.scientific-writing` | [K-Dense-AI/scientific-agent-skills](https://github.com/K-Dense-AI/scientific-agent-skills) (`main`) | 59,598 | `MIT` | `4c84072e38c381581b8217a314211d24cc20a4d3` | `skills/scientific-writing/SKILL.md` | Copyright (c) 2025 K-Dense Inc. | 14,897 B — `511a2096bebecd8cf0f8212b9d262d37154ae1ba566eb385d93ac968682edbd1` |
| 5 | `community.scientific-critical-thinking` | [K-Dense-AI/scientific-agent-skills](https://github.com/K-Dense-AI/scientific-agent-skills) (`main`) | 59,598 | `MIT` | `4c84072e38c381581b8217a314211d24cc20a4d3` | `skills/scientific-critical-thinking/SKILL.md` | Copyright (c) 2025 K-Dense Inc. | 13,146 B — `563af70571b7dcd6a96bf2e303bedfdcba623b4e9f082d58f04aacbc961fdae4` |
| 6 | `community.markdown-mermaid-writing` | [K-Dense-AI/scientific-agent-skills](https://github.com/K-Dense-AI/scientific-agent-skills) (`main`) | 59,598 | `Apache-2.0`* | `4c84072e38c381581b8217a314211d24cc20a4d3` | `skills/markdown-mermaid-writing/SKILL.md` | Clayton Young / Superior Byte Works, LLC (`@borealBytes`) & K-Dense Team (upstream origin: `SuperiorByteWorks-LLC/agent-project`) | 16,691 B — `c28a9d602fc5b55e9fa80cff493b045bb70d3cec47e2288e38051744337214c4` |
| 7 | `community.discernment-nudge` | [anthropics/skills](https://github.com/anthropics/skills) (`main`) | 204,489 | `Apache-2.0` | `c82f95bc9d46711013adb11f692bcd915f559ce0` | `skills/discernment-nudge/SKILL.md` | Anthropic PBC (`skills/discernment-nudge/LICENSE.txt`) | 10,592 B — `9191177c4a8ef11a20dace786d708506b22d43e748c71287bb823de0dc812dad` |
| 8 | `community.i-have-adhd` | [ayghri/i-have-adhd](https://github.com/ayghri/i-have-adhd) (`main`) | 64,429 | `MIT` | `f53642f735fc59f0b869111816cdb9b2ee958820` | `skills/i-have-adhd/SKILL.md` | Copyright (c) 2026 Ayoub Ghriss | 7,201 B — `88955c019bbb1419ff4b49dbb1f80a867467de6233d7865af2e06a7d7b76c7d3` |
| 9 | `community.brainstorming` | [obra/superpowers](https://github.com/obra/superpowers) (`main`) | 332,962 | `MIT` | `22f0b463e7a5e579904dd6211a520321035526f7` | `skills/brainstorming/SKILL.md` | Copyright (c) 2025 Jesse Vincent | 15,190 B — `2c9ca71f94886f9ca9f4aef055f7cafb3e1a9bdf3aeebf8f4cb547c69405d207` |
| 10 | `community.frontend-slides` | [zarazhangrui/frontend-slides](https://github.com/zarazhangrui/frontend-slides) (`main`) | 33,795 | `MIT` | `9906a34d640d2111f724544cbc50f7f130569ae1` | `SKILL.md` | Copyright (c) 2025 Zara Zhang | 28,187 B — `832994fe1dfcce2aa7ceca9a1b7b708eca94becef242713999855f4e946cf4d5` |
| 11 | `community.literature-review` | [K-Dense-AI/scientific-agent-skills](https://github.com/K-Dense-AI/scientific-agent-skills) (`main`) | 59,598 | `MIT` | `4c84072e38c381581b8217a314211d24cc20a4d3` | `skills/literature-review/SKILL.md` | Copyright (c) 2025 K-Dense Inc. | 12,869 B — `16a9e85bcdcb9bb859e1646bf836e51b22900445ba2e367d8d75be05b5a5cba8` |
| 12 | `community.research-paper-writing` | [Master-cai/Research-Paper-Writing-Skills](https://github.com/Master-cai/Research-Paper-Writing-Skills) (`main`) | 8,820 | `MIT` | `77e7c2c1ba06f7d71844873147665437a03aac1b` | `research-paper-writing/SKILL.md` | Copyright (c) 2026 Master-cai (Xudong Cai) | 4,834 B — `62ef11c06f2796c74e55ab24908ed31bafebfa0f1b736499d1615ac374cf7f6d` |

\* `K-Dense-AI/scientific-agent-skills` carries a root `LICENSE.md` (`MIT`), while `skills/markdown-mermaid-writing/SKILL.md` declares per-skill `license: Apache-2.0` in its frontmatter with original authorship attributed to Clayton Young / Superior Byte Works, LLC (`@borealBytes`) at `https://github.com/SuperiorByteWorks-LLC/agent-project` and K-Dense Team (`K-Dense Inc.`). KnowStar honors the more explicit per-skill `Apache-2.0` terms and preserves full upstream attribution.

---

## Per-Component License Notices

### MIT-Licensed Components

The following 10 skills (8 canonical repositories) are licensed under the MIT License:

1. **`obsidian-markdown`** — `https://github.com/obsidianmd/obsidian-skills` (`LICENSE` at `9c9560a870fd490b0e1a847f2c8401a50e2d931d`)
   - Copyright (c) 2026 Steph Ango (`@kepano`)
2. **`humanizer`** — `https://github.com/blader/humanizer` (`LICENSE` at `a32f24407364c74c812b43c15926d638bee1e072`)
   - Copyright (c) 2025 Siqi Chen
3. **`humanizer-zh`** — `https://github.com/op7418/Humanizer-zh` (`LICENSE` at `f4518a8eab97b8bfebc66a89d34320a89bef6930`)
   - Copyright (c) 2026 歸藏 (`@op7418`)
4. **`scientific-writing`** — `https://github.com/K-Dense-AI/scientific-agent-skills` (`LICENSE.md` at `4c84072e38c381581b8217a314211d24cc20a4d3`)
   - Copyright (c) 2025 K-Dense Inc.
5. **`scientific-critical-thinking`** — `https://github.com/K-Dense-AI/scientific-agent-skills` (`LICENSE.md` at `4c84072e38c381581b8217a314211d24cc20a4d3`)
   - Copyright (c) 2025 K-Dense Inc.
6. **`i-have-adhd`** — `https://github.com/ayghri/i-have-adhd` (`LICENSE` at `f53642f735fc59f0b869111816cdb9b2ee958820`)
   - Copyright (c) 2026 Ayoub Ghriss
7. **`brainstorming`** — `https://github.com/obra/superpowers` (`LICENSE` at `22f0b463e7a5e579904dd6211a520321035526f7`)
   - Copyright (c) 2025 Jesse Vincent
8. **`frontend-slides`** — `https://github.com/zarazhangrui/frontend-slides` (`LICENSE` at `9906a34d640d2111f724544cbc50f7f130569ae1`)
   - Copyright (c) 2025 Zara Zhang
9. **`literature-review`** — `https://github.com/K-Dense-AI/scientific-agent-skills` (`LICENSE.md` at `4c84072e38c381581b8217a314211d24cc20a4d3`)
   - Copyright (c) 2025 K-Dense Inc.
10. **`research-paper-writing`** — `https://github.com/Master-cai/Research-Paper-Writing-Skills` (`LICENSE` at `77e7c2c1ba06f7d71844873147665437a03aac1b`)
   - Copyright (c) 2026 Master-cai (Xudong Cai)

#### MIT License Text

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

### Apache-2.0-Licensed Components

The following 2 skills are licensed under the Apache License, Version 2.0. You may obtain a copy of the License in [`LICENSE-APACHE-2.0.txt`](./LICENSE-APACHE-2.0.txt) or at `http://www.apache.org/licenses/LICENSE-2.0`.

1. **`markdown-mermaid-writing`** — `https://github.com/K-Dense-AI/scientific-agent-skills` (`skills/markdown-mermaid-writing/SKILL.md` at `4c84072e38c381581b8217a314211d24cc20a4d3`)
   - Author / Originator: Clayton Young (Superior Byte Works, LLC / `@borealBytes`), `https://github.com/SuperiorByteWorks-LLC/agent-project`
   - Contributors: K-Dense Team (K-Dense Inc.)
   - License: `Apache-2.0` (per-skill frontmatter). Wrapped at runtime by KnowStar per §4(b) notice above.
2. **`discernment-nudge`** — `https://github.com/anthropics/skills` (`skills/discernment-nudge/SKILL.md` and `skills/discernment-nudge/LICENSE.txt` at `c82f95bc9d46711013adb11f692bcd915f559ce0`)
   - Publisher / Copyright Holder: Anthropic PBC
   - License: `Apache-2.0` (per-skill `LICENSE.txt` archived as `LICENSE-APACHE-2.0.txt`, SHA-256 `bc6b3af2f331cbc7fb0da1344efb2cbe5877a31498b4d70dbc7000f3405a1362`). Wrapped at runtime by KnowStar per §4(b) notice above.
