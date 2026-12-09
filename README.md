<div align="center">

# ⭐ KnowStar

**AI 驱动的一站式学习与科研桌面工作台** · [English](./README.en.md)

导入课件、电子书与学术论文，内置 7 大专职智能体、认知掌握度引擎与端到端实证科研工作台——覆盖从预习 / 学习 / 练习 / 错题 / 复习到 7 源文献检索、PRISMA 筛选、50 篇文献对比综述、审稿模拟、黑板协同撰写、声明引文审计与顶会 LaTeX 导出的全链路。

</div>

## ✨ 核心特性

- 📚 **多格式导入与阅读**：支持 PDF / PPTX / DOCX / EPUB / Markdown / TXT，集成 RapidOCR 扫描件识别、可选视觉模型理解、`bge-m3` + FTS5 混合检索及内置双栏原文阅读器与页码跳转
- 🕵️ **7 大专职智能体（RBAC 权限隔离 + 跨模型工具调用 / JSON-Action 回退）**：
  - **学习智能体（3 个交互式会话）**：`socratic-coach`（四阶防剧透脚手架）、`feynman-examiner`（费曼反向教学与迁移答辩）、`misconception-diagnostician`（临床级错因反驳与确定性变式题通过闭环）
  - **科研智能体（4 个后台工作流）**：`literature-scout`（联邦检索 + 引文滚雪球 + HITL PRISMA 筛选）、`research-design-advisor`（苏格拉底式研究问题聚焦与红队方案挑刺）、`manuscript-drafter`（预灌注分节撰写与确定性不变量守护学术润色）、`claim-citation-auditor`（零 Token Rust 确定性校验器 + 独立空白上下文 `Reasoner` 蕴含核查，物理零正文写入权限）
- 🧠 **认知掌握度引擎（Cognitive Mastery Engine）**：基于时间衰减、难度加权与前置知识门控的掌握度模型及 `learning_evidence` 证据账本；支持 FSRS 交错式每日排程、知识点级（KP-scoped）交互微组件、跨概念 `transfer-challenge`（"找茬 / Spot the Flaw"）以及防剧透掌握度感知 AI 助教
- 🔬 **端到端实证科研工作台（Research Workbench）**：
  - **7 源联邦检索与安全入库**：并发检索 arXiv / DBLP / OpenAlex / Semantic Scholar / Crossref / PubMed / bioRxiv & medRxiv 并自动去重（支持服务端年份过滤）；提供 SSRF 防护与 DNS 固定的 OA PDF 下载解析、DOI / arXiv 标识符直达导入，以及 `.bib` / `.ris` / Zotero 数据目录导入与 BibTeX / RIS / APA 7th / GB/T 7714-2015 引用导出
  - **6 表 SQLite 科研黑板（Research Blackboard）**：贯穿课题全流程的持久化协同账本——研究宪章（Charter）、PRISMA 筛选台账（Screening）、结构化证据矩阵（Evidence Matrix）、基于 CSV/JSON 与 SHA-256 溯源的确定性实验事实库（`result_fact`）、分节手稿编辑器（Sectioned Manuscript Editor）与声明审计台账（Claim Audit）
  - **50 篇级 Map-Reduce 综述与多角色审稿**：支持最高 50 篇论文的 Map-Reduce 架构 `compare-matrix` 横向对比矩阵（可交互表格与 CSV / Markdown / DOCX / PDF 导出）与双引用溯源 `literature-review`；内置 3 审稿人并行 `peer-review` + 领域主席（Area Chair）Meta-Review 与 Rebuttal 模拟、可交互实验复现性核查清单与 Idea 衍生
  - **深度精读、页级笔记与引文图谱**：提供论文速读卡（TL;DR JSON）、Keshav 三遍精读法与双语公式术语精读 Skills；阅读器划词支持学术双语翻译、公式拆解与页级科研笔记；本地缓存的 1-hop / 2-hop 引文与被引图谱支持按年份、引用数与关系过滤，一键收藏或下载推荐论文 OA PDF
- 🗂️ **灵活组织模式**：支持课程（Courses）、独立单文件（Single-File）、跨课程学习计划（Study Plans + FSRS 交错式每日排程）与科研课题（Research Projects）
- 🧭 **五阶段学习流**：
  - **预习**：课程导读、前置知识自检与诊断小测
  - **正式学习**：三档详细度讲义（含公式/图表/原文引用）、知识点抽取与断点续跑 TaskRunner
  - **课后练习**：学科加权出题、客观题自动判分、主观题 Rubric AI 批改与申诉、真题导入与跨概念 `transfer-challenge`
  - **错题集**：拍照录入、错因分类、错因诊断智能体与针对性变式题训练
  - **复习**：FSRS 间隔重复记忆卡、知识掌握度图谱与考前速记单
- 💬 **上下文 AI 助教**：基于 RAG 检索、掌握度防剧透感知与当前上下文（课程 / 计划 / 资料 / 知识点 / 错题 / 产物 / 论文 / 科研课题）流式问答，支持持久化会话与可点击的原文页码引用
- 🧩 **Skills 管理器**：13 个内置学习 Skills（含 `transfer-challenge`）、8 个内置科研 Skills、12 个社区精选开源 Skills（含文献综述与科研写作），支持启用/禁用切换、可视化/YAML 自定义 Skill 编辑器，以及 `SKILL.md` / `.ksskill` 导入与导出
- 🤖 **多模型路由与顶会级导出**：默认 DeepSeek，兼容 OpenAI-compatible / Anthropic / Gemini，支持可选轻量快速模型路由（`ModelRole::Fast`）与多服务商费用估算；支持导出 **CS 顶会（NeurIPS / ICLR / ACL / IEEE）LaTeX + BibTeX `.zip` 源码包**、Typst 参考文献排版 PDF、Markdown、ZIP、Pandoc DOCX、Anki（`.apkg` / `.csv`）与思维导图（HTML / XMind / OPML）
- 🔒 **本地优先**：数据、科研黑板与向量索引存储于本地 SQLite，API Key 加密存放于系统钥匙串

## 🏗️ 技术栈

Tauri 2 · React 19 + TypeScript · Rust · SQLite · Python sidecar（解析 / OCR / 嵌入）

## 🚀 本地开发

前置：Node.js ≥ 22、pnpm ≥ 10、Rust stable、Python 3.12 + [uv](https://docs.astral.sh/uv/)。

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

更多细节见 [CONTRIBUTING.md](./CONTRIBUTING.md)。

## 📜 许可

[AGPL-3.0](./LICENSE)
