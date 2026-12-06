<div align="center">

# ⭐ KnowStar

**AI 驱动的一站式学习与科研桌面工作台** · [English](./README.en.md)

导入课件、电子书与学术论文，自动生成预习 / 正式学习 / 课后练习 / 错题集 / 复习全流程学习资料，并支持多源文献检索、OA PDF 导入、文献对比综述、审稿模拟与引文图谱。

</div>

## ✨ 核心特性

- 📚 **多格式导入与阅读**：支持 PDF / PPTX / DOCX / EPUB / Markdown / TXT，集成 RapidOCR 扫描件识别、可选视觉模型理解、`bge-m3` + FTS5 混合检索及内置双栏原文阅读器与页码跳转
- 🔬 **一站式科研工作台（Research Hub）**：
  - **多源文献检索与安全入库**：并发检索 arXiv / OpenAlex / Semantic Scholar / Crossref 并自动去重，支持 SSRF 防护与 DNS 固定的 OA PDF 下载解析、DOI / arXiv 标识符直达导入，以及 `.bib` / `.ris` / Zotero 数据目录导入与 BibTeX / RIS / APA 7th / GB/T 7714-2015 引用导出
  - **深度精读与页级笔记**：提供论文速读卡（TL;DR JSON）、Keshav 三遍精读法与双语公式术语精读 Skills；阅读器划词菜单支持学术双语翻译、公式拆解与页码级科研笔记沉淀
  - **多篇对比与文献综述**：支持 2–12 篇论文横向对比矩阵（可交互表格与 CSV / Markdown / DOCX / PDF 导出）及双引用溯源主题式文献综述
  - **审稿模拟、复现清单与 Idea 衍生**：顶会风格审稿报告 + AI 助教 Rebuttal 模拟、可交互实验复现性核查清单，以及研究空白与 Idea 衍生
  - **引文关系图谱**：本地缓存的 1-hop / 2-hop 引文与被引图谱，支持按年份、引用数与关系过滤，一键收藏或下载推荐论文 OA PDF
- 🗂️ **灵活组织模式**：支持课程（Courses）、独立单文件（Single-File）、跨课程学习计划（Study Plans + 每日学习排程）与科研课题（Research Projects）
- 🧭 **五阶段学习流**：
  - **预习**：课程导读、前置知识自检与诊断小测
  - **正式学习**：三档详细度讲义（含公式/图表/原文引用）、知识点抽取与断点续跑 TaskRunner
  - **课后练习**：学科加权出题、客观题自动判分、主观题 Rubric AI 批改与申诉、真题导入
  - **错题集**：拍照录入、错因分类与针对性变式题训练
  - **复习**：FSRS 间隔重复记忆卡、知识掌握度图谱与考前速记单
- 💬 **上下文 AI 助教**：基于 RAG 检索与当前上下文（课程 / 计划 / 资料 / 知识点 / 错题 / 产物 / 论文 / 科研课题）流式问答，支持持久化会话与可点击的原文页码引用
- 🧩 **Skills 管理器**：12 个内置学习 Skills、8 个内置科研 Skills、12 个社区精选开源 Skills（含文献综述与科研写作），支持启用/禁用切换、可视化/YAML 自定义 Skill 编辑器，以及 `SKILL.md` / `.ksskill` 导入与导出
- 🤖 **多模型与多格式导出**：默认 DeepSeek，兼容 OpenAI-compatible / Anthropic / Gemini；支持导出 Markdown、ZIP、Pandoc DOCX、Typst PDF、Anki（`.apkg` / `.csv`）与思维导图（HTML / XMind / OPML）
- 🔒 **本地优先**：数据与向量索引存储于本地 SQLite，API Key 加密存放于系统钥匙串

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
