<p align="center">
  <img src="docs/brand/assets/knowstar-banner.svg" alt="智星 KnowStar" width="100%">
</p>

<h1 align="center">智星 KnowStar</h1>

<p align="center">
  <b>本地优先的 AI 认知学习与全生命周期实证科研桌面工作台</b><br>
  <sub>五阶段掌握度主动学习 · 五阶段黑板实证科研 · 双轨认识论防幻觉 · iOS 26 液态毛玻璃</sub>
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><img src="https://img.shields.io/github/v/release/zhaoxc857/Knowstar?color=6366F1&label=Release&logo=github" alt="Latest Release"></a>
  <a href="https://github.com/zhaoxc857/Knowstar/releases"><img src="https://img.shields.io/badge/Tauri_2-Rust_Core-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2"></a>
  <a href="https://react.dev/"><img src="https://img.shields.io/badge/React_19-Liquid_Glass_UI-61DAFB?logo=react&logoColor=111827" alt="React 19"></a>
  <a href="#9-大专职智能体与双轨防幻觉机制"><img src="https://img.shields.io/badge/Specialized_Agents-9_RBAC-6366F1" alt="9 Specialized Agents"></a>
  <a href="#系统架构"><img src="https://img.shields.io/badge/SQLite_Schema_v17-WAL_%2B_FTS5-003B57?logo=sqlite&logoColor=white" alt="SQLite WAL"></a>
  <a href="sidecar/pyproject.toml"><img src="https://img.shields.io/badge/Python_3.12-bge--m3_%2B_PDF-3776AB?logo=python&logoColor=white" alt="Python 3.12 Sidecar"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-34A853" alt="License: AGPL-3.0"></a>
</p>

<p align="center">
  <a href="#安装与启动"><b>安装</b></a> ·
  <a href="#系统架构"><b>架构</b></a> ·
  <a href="#9-大专职智能体与双轨防幻觉机制"><b>专职智能体</b></a> ·
  <a href="#五阶段实证科研工作台"><b>科研工作台</b></a> ·
  <a href="#认知掌握度与五阶段学习流"><b>认知学习</b></a> ·
  <a href="#全链路性能与工程验证"><b>性能实测</b></a> ·
  <a href="CONTRIBUTING.md"><b>参与开发</b></a>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <b>中文</b> · <a href="README.en.md">English</a>
</p>

<p align="center">
  <img src="docs/brand/assets/readme-overview.svg" alt="智星双主线全景：左侧为五阶段认知掌握度学习工作台（预习、正式学习、课后练习、错题集、FSRS 复习与 3 个交互式学习智能体）；右侧为五阶段实证科研工作台（选题与文献、研究宪章、数据集构建、实验与事实、分节手稿与零写权限独立引文审计，配套 6 个科研智能体与双轨防幻觉机制）。" width="100%">
</p>

把课件、电子书与学术论文放进同一个本地知识工作台：**智星（KnowStar）** 围绕**深度学习**与**实证科研**两条核心主线设计，不再把复杂的知识工程简化成单一的“文档聊天框”：

* **认知掌握度驱动的主动学习闭环**：导入多格式教材与课件后，通过 `learning_evidence` 证据账本记录时间衰减、难度权重与前置知识点依赖；串联**预习 → 正式学习 → 课后练习 → 错题集 → FSRS 间隔复习**五阶段，配合防剧透启发导师、费曼反向答辩与错因临床诊断，让 AI 辅助理解而不是替你思考。
* **贯通五阶段的黑板实证科研流**：从 **① 选题与 7 源文献检索 → ② 定方向（研究宪章） → ③ 数据集构建与泄漏审查 → ④ 实验设计与 SHA-256 事实台账 → ⑤ 分节手稿撰写与声明引文审计**，由本地 **8 表 SQLite 科研黑板** 跨阶段持久化全部研究资产，一键导出 CS 顶会 LaTeX + BibTeX 源码包。
* **既不扼杀发散灵感、又严防模型幻觉的双轨机制**：内置 `Exploration`（发散探索轨）与 `Grounded`（证据强约束轨）双模协议——选题与构思阶段鼓励跨学科假设推演（自动标记 `[待验证假设]` 并清洗伪造 DOI）；实验解读与论文撰写阶段强制每条引文绑定本地在库文献、每个实验指标溯源至 `result_fact` 事实台账，并由物理零写权限的 `claim-citation-auditor` 在独立空白上下文中完成原文蕴含核查。

<table>
  <tr>
    <td align="center" width="25%"><b>9 大专职智能体</b><br><sub>3 学习交互 + 6 科研工作流<br>RBAC 工具白名单硬隔离</sub></td>
    <td align="center" width="25%"><b>7 源 + 50 篇级</b><br><sub>学术联邦检索、Zotero 互通<br>与 Map-Reduce 对比综述</sub></td>
    <td align="center" width="25%"><b>−79.9% / 2,800×</b><br><sub>首屏主包体积收敛至 461 kB<br>与 SHA-256 文档解析缓存加速</sub></td>
    <td align="center" width="25%"><b>iOS 26 液态毛玻璃</b><br><sub>7 套主题 · 顶栏快捷调节浮窗<br>动态视频与 Wallpaper Engine 直连</sub></td>
  </tr>
</table>

> [!NOTE]
> **100% 本地优先（Local-First）**：所有导入文档、解析分块、`bge-m3` 向量索引、掌握度记录、科研黑板与三级跨会话智能体记忆均保存在本地 SQLite 数据库中；模型 API Key 仅加密存放于操作系统原生钥匙串（OS Keychain）。

## 目录

- [安装与启动](#安装与启动)
- [系统架构](#系统架构)
- [9 大专职智能体与双轨防幻觉机制](#9-大专职智能体与双轨防幻觉机制)
- [五阶段实证科研工作台](#五阶段实证科研工作台)
- [认知掌握度与五阶段学习流](#认知掌握度与五阶段学习流)
- [iOS 26 液态毛玻璃与动态壁纸引擎](#ios-26-液态毛玻璃与动态壁纸引擎)
- [全链路性能与工程验证](#全链路性能与工程验证)
- [多模型路由与安全边界](#多模型路由与安全边界)
- [仓库结构与参与开发](#仓库结构与参与开发)
- [开源许可](#开源许可)

## 安装与启动

<table>
<tr>
<td width="50%" valign="top">

**本地源码开发启动**

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

启动后将同时拉起 Vite 前端热更新、Tauri 2 Rust 核心进程与 Python 算力 Sidecar。首次进入自动弹出引导向导配置模型 API Key。

</td>
<td width="50%" valign="top">

**下载 v0.7.0 Lite 桌面安装包**

在 [GitHub Releases](https://github.com/zhaoxc857/Knowstar/releases/tag/v0.7.0) 选择对应系统的文件，下载后可用同页的 `SHA256SUMS.txt` 核对校验值。

- Windows 10 / 11 x64 选 `KnowStar_0.7.0_x64-setup.exe`（中英双语 NSIS 安装器）
- macOS 12+ 的 Apple Silicon 机型选 `KnowStar_0.7.0_aarch64.dmg`，Intel 机型选 `KnowStar_0.7.0_x64.dmg`
- Debian / Ubuntu x86_64 选 `KnowStar_0.7.0_amd64.deb`

Lite 版内置 Python Sidecar。`bge-m3` 模型和 Pandoc、Typst 导出工具按需下载，首次下载需要联网。

**升级前请保留 v1 备份。** 在 v0.6.1 的「设置 → 备份与同步」中导出 `.ksbackup`，保存在工作区外。v0.7.0 本地导出改用 v2，可读取 v1 和 v2。WebDAV 和 S3 仍上传 v1。如需回退到 v0.6.1，请在空工作区恢复 v1 备份，旧版无法读取 v2。

系统临时目录需要容纳未加密的 ZIP 和导出时的数据库副本，恢复时还要为解压和回滚预留空间。详见[升级与回退步骤](docs/releases/v0.7.0.md)。

多端发布由 `v*` 版本标签或手动触发 Release 工作流启动，也可以通过 `pnpm release` 发起发布。

</td>
</tr>
</table>

> [!WARNING]
> **开发环境前置要求**：**Node.js ≥ 22**、**pnpm ≥ 10**、**Rust stable** 工具链，以及 **Python 3.12 + [uv](https://docs.astral.sh/uv/)**。
> 如需使用 Pandoc DOCX 导出或旧版二进制 `.ppt` / `.doc` 自动转换，可在系统 `PATH` 中按需配置 Pandoc 与 LibreOffice（也可运行 `scripts/fetch-export-bins.py` 获取导出工具链）。

<details>
<summary><b>各平台运行与动态壁纸注意事项</b></summary>

- **Windows**：基于系统 WebView2 渲染；本地 `.mp4` / `.webm` 动态视频壁纸与 Steam **Wallpaper Engine** 工坊资产经由内置 `http://ks-media.localhost` 自定义协议以 HTTP `206 Partial Content` 分片流式加载，无需拷贝巨型视频进内存。
- **macOS**：自编译未公证的 `.app` 包首次打开如遇 Gatekeeper 提示，拖入「应用程序」后执行一次 `xattr -cr /Applications/KnowStar.app` 即可；API Key 存储于 macOS Keychain。
- **Linux**：需安装 `libwebkit2gtk-4.1`、`libgtk-3` 及系统 Secret Service 凭据服务（如 `gnome-keyring`）。当窗口最小化或切至后台失焦时，动态视频壁纸与毛玻璃极光动画均会自动暂停以降低 GPU/CPU 占用。

</details>

## 系统架构

<p align="center">
  <img src="docs/brand/assets/readme-architecture.svg" alt="智星三层本地优先架构：顶层为 React 19 + TypeScript + Tailwind CSS 4 构建的液态毛玻璃界面、学习舱、五阶段科研台与 ks-sandbox 隔离微组件；中层为 Tauri 2 Rust 核心，包含 9 大专职智能体循环、双轨认识论防幻觉守卫、TaskRunner 断点续跑、混合 RAG 检索引擎与 7 源学术网关；底层为本地 SQLite 数据库（架构 v17，WAL 模式）、Python 3.12 ONNX Sidecar 与系统原生钥匙串。" width="100%">
</p>

智星采用职责清晰的**三进程/三层本地优先桌面架构**：

1. **React 19 表现与交互层（`apps/desktop/src`）**：负责三层动态透明度液态毛玻璃渲染、纯净学习计划首页、双栏 PDF/PPTX 原文阅读器（支持页码定位与划词学术动作）、五阶段课程学习舱、五阶段实证科研工作台，以及运行于零 IPC 权限 `ks-sandbox://` 协议下的知识点交互式微组件。
2. **Rust 确定性业务内核（`apps/desktop/src-tauri`）**：承载 SQLite 事务与 Schema 迁移、支持断点续跑的多步 `TaskRunner` 与 Skill 模板引擎、`FTS5 + Cosine` 混合 RAG 检索与指纹失效缓存、9 大 RBAC 专职智能体执行循环（`agent_loop`）、双轨认识论校验器（`epistemic.rs`）、7 源学术并发检索 Single-Flight 合并，以及 LaTeX / Typst / Pandoc / XMind 出版级导出器。
3. **Python 3.12 离线算力 Sidecar（`sidecar/ks_sidecar`）** 通过标准输入输出上的 JSON-RPC 与 Rust 内核通信，负责 PDF 解析和本地向量嵌入。Rust 内核负责其他格式的解析、扫描识别调度及 Anki 闪卡导出。

## 9 大专职智能体与双轨防幻觉机制

<p align="center">
  <img src="docs/brand/assets/readme-agents-workflow.svg" alt="智星 9 大专职智能体矩阵：上方为学习域 3 大交互式智能体（socratic-coach、feynman-examiner、misconception-diagnostician）；下方为科研域按五阶段接力的 6 大黑板智能体（literature-scout、research-design-advisor、dataset-architect、experiment-analyst、manuscript-drafter、claim-citation-auditor）。" width="100%">
</p>

智星将不同阶段的认知与科研任务拆解为 **9 个具备独立状态机（`agent.yaml`）、中英双语提示词模板与硬隔离 RBAC 工具白名单的专职智能体**，同时兼容原生 Function Calling 与跨模型 JSON-Action 回退：

* **学习域（3 个交互式会话智能体）**
  * `socratic-coach`（苏格拉底启发导师）：执行四阶防剧透脚手架，依据学习者当前知识点掌握度动态控制提示粒度，引导自主推导。
  * `feynman-examiner`（费曼反向答辩考官）：由学习者用通俗语言讲授概念，考官针对隐含前提、边界反例与跨领域迁移连续追问，输出结构化掌握度证据。
  * `misconception-diagnostician`（临床级错因诊断师）：对比剖析错误直觉（`flawed_rule`）与核心不变量（`invariant_rule`），**要求学习者实测答对生成的确定性变式题**后方可闭环销账。
* **科研域（6 个五阶段黑板工作流智能体）**
  * **① 选题与文献** `literature-scout`：7 源联邦检索、双向引文滚雪球与人机协同 PRISMA 纳排筛选入账（`research_screening`）。
  * **② 定方向与设计** `research-design-advisor`：苏格拉底式研究问题聚焦、可证伪假设树构建、研究宪章补丁提议（`research_charter`）与红队方案挑刺。
  * **③ 数据集构建** `dataset-architect`：数据源溯源与许可评估、采集/清洗/标注 JSON Schema 设计、分层/时序划分与训练-测试泄漏审查；写入 `research_dataset_spec` 并受 **`frozen` 冻结写保护锁** 约束。
  * **④ 实验与实证** `experiment-analyst`：设计算力公平的基线对比矩阵、组件消融实验与统计显著性检验方案；**所有实证结果解读强制绑定 `result_fact` SHA-256 事实编号（`{{fact:N###}}`）**，杜绝编造指标与显著性。
  * **⑤ 手稿撰写** `manuscript-drafter`：预灌注宪章、数据集规格、实验事实与 RAG 文献分块起草各章节，并提供确定性不变量守恒润色（严禁篡改引文锚点、数学公式与已绑定数值）。
  * **⑤ 声明引文审计** `claim-citation-auditor`：结合零 Token Rust 确定性引文/数值 Linter 与独立空白上下文 `Reasoner` 原文蕴含核查；**在 RBAC 层物理剥夺一切正文写入与记忆修改权限**，确保审计绝对独立。

### 双轨认识论防幻觉协议（`Exploration` vs `Grounded`）

为了在**“保护科研早期的发散创造力”**与**“杜绝论文定稿阶段的模型幻觉”**之间取得工程平衡，智星在后端 `epistemic.rs` 与科研工作台顶栏实现了可随时切换的双轨契约：

| 对比维度 | `Exploration` 发散探索轨（阶段 ①–③ 默认） | `Grounded` 证据强约束轨（阶段 ④–⑤ 默认） |
|---|---|---|
| **核心定位** | 面向头脑风暴、选题构思、跨学科类比与新数据集设计，充分释放发散思维 | 面向实验结果分析、文献综述、论文正文起草与引文核查，执行零无源断言契约 |
| **假设与未知处理** | 允许提出未经证实的推演，后置校验器自动核验并补齐 **`[待验证假设]`** / **`[Hypothesis]`** 标记 | 未完成的实验数据必须使用 `[TBD]` 或绑定 `pending` 事实占位符，禁止外推猜测 |
| **Rust 确定性守卫** | 扫描正文中的所有 DOI、`[[cite:...]]`、`\cite{}` 与 `{{fact:...}}`，比对本地 SQLite 与当轮真实工具返回，**精准清洗伪造的外部标识符** | 强制校验每条文献引用均存在于本地文献库、每个 `{{fact:N###}}` 均为 `observed` 状态，并自动检测定量句子中未绑定的游离实验数字 |

### 三级跨会话记忆与 KV-Cache 前缀稳定化

* **三级作用域记忆账本（`agent_memories`）**：按 `global`（全局偏好）、`course`（课程薄弱概念画像）与 `research_project`（课题核心假设、已确认数据集规范、关键实证结论）隔离持久化，支持智能体工具自主召回/保存以及前端 `AgentMemoryModal` 置顶、编辑与清理。
* **静态前缀稳定化与历史无损折叠**：`agent_loop` 将纯静态系统提示词与固定顺序工具定义锁定在 `messages[0]`，将动态认识论契约与召回记忆置于 `messages[1]`，大幅提升服务端 KV-Cache 命中率；超长多轮工具历史在严格保持 `Assistant(tool_calls) ↔ Tool` 成对完整性的前提下自动摘要折叠。

## 五阶段实证科研工作台

| 阶段与模块 | 核心工程能力 |
|---|---|
| **7 源联邦检索与安全入库** | 并发检索 **arXiv、DBLP、OpenAlex、Semantic Scholar、Crossref、PubMed、bioRxiv / medRxiv**（支持服务端年份过滤、跨源去重与并发 Single-Flight 请求合并）；提供带 SSRF 防护与逐跳 DNS 固定的 OA PDF 下载解析；支持 DOI / arXiv ID 直达、`.bib` / `.ris` / **Zotero 本地数据目录** 导入，以及 **BibTeX / RIS / APA 7th / GB/T 7714-2015** 标准引用导出 |
| **8 表 SQLite 科研黑板** | 贯穿课题全周期的结构化协同台账：`research_charter`（研究宪章）、`research_screening`（PRISMA 纳排筛选）、`paper_evidence`（结构化证据提取）、`research_dataset_spec`（数据集策展与冻结锁）、`result_fact`（CSV/JSON 导入 + SHA-256 溯源实验事实库）、`research_experiment_plan`（基线消融与统计检验）、`manuscript_section`（分节手稿树）与 `claim_audit`（逐句声明审计） |
| **50 篇级综述与同行盲审模拟** | 支持最高 **50 篇论文** 的 Map-Reduce 横向对比矩阵（`compare-matrix`，可交互筛选并导出 CSV / Markdown / DOCX / PDF）与双引用溯源综述（`literature-review`）；内置 **3 审稿人并行 `peer-review` + Area Chair 元审稿**、交互式 Rebuttal 答辩演练、实验复现性核查清单（Reproducibility Checklist）与灵感衍生（`idea-spark`） |
| **深度精读与引文图谱** | 提供论文速读卡（TL;DR JSON）、Keshav 三遍精读法、双语公式与术语精读；阅读器划词即享学术翻译、公式拆解与页级科研笔记；本地缓存 1-hop / 2-hop 引文与被引图谱，支持按年份、引用量与边关系过滤及一键收藏抓取 OA PDF |
| **顶会 LaTeX 与学术排版导出** | 一键导出 **CS 顶会（NeurIPS / ICLR / ACL / IEEE）LaTeX + BibTeX `.zip` 源码工程包**、Typst 参考文献排版 PDF、Pandoc DOCX、Markdown 及思维导图（HTML / XMind / OPML） |

## 认知掌握度与五阶段学习流

* **纯净学习计划首页与灵活工作区**：首页纯粹聚焦 **今日排程任务（Today's Tasks）** 与 **学习计划（Study Plans）**，无任何冗余干扰；同时支持按 **课程（Courses）**、**独立单文件（Single-File，支持一键升级或并入正式课程）** 与跨课程计划组织学习资料（PDF / PPTX / DOCX / EPUB / Markdown / TXT）。
* **五阶段闭环学习路径**：
  1. **预习（Preview）**：生成课程全局导读、前置知识就绪度自检与摸底诊断小测。
  2. **正式学习（Study）**：生成精要 / 标准 / 深度三档讲义（含 KaTeX 数学公式、Mermaid 图表与可点击原文页码引用 `[[cite:chunkId|p.N]]`）、抽取知识点图谱，并支持在隔离沙箱中生成知识点级交互式微组件。
  3. **课后练习（Practice）**：按学科特点加权出题、客观题自动判分、主观题 Rubric AI 细粒度批改与申诉复议、历年真题试卷解析导入，以及跨概念 `transfer-challenge`（“找茬 / Spot the Flaw”）。
  4. **错题集（Mistakes）**：拍照或截图 OCR 录入、AI 错因分类、错因诊断智能体会话与针对性变式题训练。
  5. **复习（Review）**：FSRS 间隔重复记忆闪卡（支持导出 **Anki `.apkg` / `.csv`**）、认知掌握度演化知识图谱与考前速记单。
* **上下文 AI 助教**：基于 `bge-m3` + FTS5 混合 RAG 检索与掌握度防剧透感知的流式问答抽屉与独立模型游乐场（Playground），支持课程、计划、资料、知识点、错题、产物、论文与科研课题八大上下文作用域的持久化会话及原文页码一键跳转。
* **Skills 管理器**：内置 **14 个学习 Skills**、**8 个科研 Skills** 与 **12 个社区精选开源 Skills**（共 34 个可复用工作流），支持启用/禁用切换、可视化与 YAML 双模自定义 Skill 编辑器，以及标准 **`SKILL.md`** 与 `.ksskill` 包导入导出。

## iOS 26 液态毛玻璃与动态壁纸引擎

* **全站统一三层液态毛玻璃（Liquid Glass Design System）**：基于 `--ks-glass-chrome-alpha`（导航与外层面板）、`--ks-glass-surface-alpha`（卡片与输入控件）与 `--ks-glass-dense-alpha`（浮层、抽屉与模态框）建立通透一致的层次秩序，配备顶部高光折射边（Specular Rim）、护眼对比度遮罩与 `reducedTransparency` 无障碍高对比降级。
* **7 套主题预设与顶栏快捷外观浮窗（Quick Appearance HUD）**：内置 `iOS 26 冰晶`、`极夜星河`、`暖砂羊皮纸`、`深海琉璃`、`星云紫晶`、`极简纯境` 与 `自定义` 模式，支持亮色 / 暗色 / 跟随系统切换；点击顶栏外观按钮即可在任意页面实时拖动滑块调节组件透明度（`0.35–0.96`）、模糊半径（`0–40px`）、饱和度与壁纸暗角。
* **动态视频壁纸与本地 Wallpaper Engine 工坊直连**：支持内置极光流体动画壁纸、本地高清图片及最高 `150 MiB` `.mp4` / `.webm` 动态视频壁纸（通过 `ks-media://` HTTP `206` 分片流式播放）；自动扫描本机 Steam 库（含跨盘 `libraryfolders.vdf`）下的 **Wallpaper Engine 工坊目录（`workshop/content/431960`）** 并安全解析 `project.json`（视频原生播放，Scene/Web 自动降级为高清封面 + 动态环境光晕）；窗口失焦或隐藏时自动暂停解码以节省系统功耗，且全程**零 Agent Token 开销**。

## 全链路性能与工程验证

<p align="center">
  <img src="docs/brand/assets/readme-evidence-chart.svg" alt="左：前端主入口 JS 从 2,292.1 kB 降至 461.3 kB（-79.9%），Gzip 从 650.2 kB 降至 128.7 kB（-80.2%）。右：Python Sidecar SHA-256 内容哈希缓存在数字 PDF 解析上提速 2,800.7 倍，扫描件 OCR 提速 1,753.9 倍，视觉图像预处理提速 363.8 倍，bge-m3 批量向量化提速 248.5 倍。" width="100%">
</p>

| 优化层级 | 核心手段与实测结果 |
|---|---|
| **前端按需路由分包** | 除首页外 **13/14 条路由全部按需懒加载**（含 `preloadRouteForPathname` 预热），剥离 `pdfjs-dist` / `mermaid` / `katex` 异步 Chunk，主入口 JS 由 `2,292.08 kB` 降至 **`461.29 kB`（Gzip `128.67 kB`，缩减 `79.9%`）** |
| **Sidecar SHA-256 多级缓存** | 文档解析（自动核验关联幻灯片/图片产物落盘完整性）、视觉图像缩放与 `bge-m3` 向量化全链路引入线程安全 SHA-256 LRU 缓存与长度排序动态批处理，数字 PDF 重复解析由 `711.5 ms` 降至 **`0.25 ms`（`2,800.7×`）** |
| **SQLite 与流式 IPC 调优** | SQLite 开启 `WAL + synchronous=NORMAL + temp_store=MEMORY + 256MB mmap` 与复合热点索引；LLM 流式响应采用 **首包 0ms 直通 + 后续 16ms（~60fps）帧合并**，兼顾极低首字延迟与丝滑渲染 |
| **自动化测试与契约检查** | [CI](.github/workflows/ci.yml) 覆盖 Rust、前端、Python Sidecar、离线端到端测试和跨栈契约检查。[v0.7.0 开发说明](docs/v0.7.0-development.md) 记录了本地备份的内存测试方法与适用范围。 |

## 多模型路由与安全边界

默认支持 **DeepSeek**，全面兼容 **Anthropic Claude**、**Google Gemini**、**OpenAI** 及任意 **OpenAI 兼容接口**（Ollama、vLLM、LM Studio、OpenRouter、SiliconFlow 等本地或云端服务），可为 **`Main`**（主力生成）、**`Reasoner`**（深度推理与独立引文审计）、**`Fast`**（轻量快速分类/摘要）与 **`Vision`**（图表与拍照错题识别）分别指定模型并实时估算费用。

<p align="center">
  <img src="https://img.shields.io/badge/DeepSeek-4D6BFE?style=flat-square" alt="DeepSeek">
  <img src="https://img.shields.io/badge/Claude-D97757?style=flat-square" alt="Claude">
  <img src="https://img.shields.io/badge/OpenAI-412991?style=flat-square" alt="OpenAI">
  <img src="https://img.shields.io/badge/Gemini-4285F4?style=flat-square" alt="Gemini">
  <img src="https://img.shields.io/badge/OpenRouter-6467F2?style=flat-square" alt="OpenRouter">
  <img src="https://img.shields.io/badge/SiliconFlow-7C3AED?style=flat-square" alt="SiliconFlow">
  <img src="https://img.shields.io/badge/%E9%80%9A%E4%B9%89%E5%8D%83%E9%97%AE-615CED?style=flat-square" alt="通义千问">
  <img src="https://img.shields.io/badge/GLM-3B5BDB?style=flat-square" alt="GLM">
  <img src="https://img.shields.io/badge/Kimi-1A1A1A?style=flat-square" alt="Kimi">
  <img src="https://img.shields.io/badge/Ollama-555555?style=flat-square" alt="Ollama">
  <img src="https://img.shields.io/badge/vLLM-0F62FE?style=flat-square" alt="vLLM">
  <img src="https://img.shields.io/badge/LM_Studio-10A37F?style=flat-square" alt="LM Studio">
</p>

### 连接 ChatGPT 套餐

在首次设置中选择 **ChatGPT**，或打开 **设置 → 模型 → ChatGPT 套餐**。点击「使用 ChatGPT 继续」，在系统浏览器中选择账户和工作区，再单独允许使用套餐。回到智星后，可以在助教里为当前对话选择模型，也可以点击「设为主模型」作为全局默认。登录本身不会替换已有模型，只有获得套餐权限后才能发起请求。

符合条件的请求会使用 ChatGPT 套餐额度或点数。请在 [ChatGPT 用量](https://chatgpt.com/settings/usage) 中查看实际用量和限制。智星不按 API 单价估算这些请求，也不会为此自动切换服务商。使用该模型时，请求中的提示、选区和相关资料会发送至 OpenAI。登录凭据保存在系统凭据库中，不进入工作区备份。退出后可以重连同一账户，换机时需重新添加。

此功能遵循 [OpenAI 开源客户端授权说明](https://developers.openai.com/siwc/token-sharing-open-source) 与 [预览限制](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)。模型和权限以授权结果为准。

底层内置多重纵深安全防护：**系统钥匙串加密存储 API Key**、**智能体工具白名单 RBAC 硬鉴权**、**数据集 `frozen` 冻结写保护锁**、**`ks-sandbox://` 零 Tauri IPC 权限微组件隔离**、**`ks-media://` 二次 `canonicalize` 防目录穿越与可执行文件过滤**，以及 **OA PDF 下载逐跳 DNS 解析与私有网段 SSRF 拦截**。

### 在助教中切换模型和技能

在助教侧栏或完整对话页点击输入框下方的模型名，或在新行输入 `/model` 并按回车。输入模型名或服务商筛选，用 ↑ ↓ 选择，回车确认，Esc 取消。下一条消息使用新模型。已发送的消息和草稿会保留。选择只对当前对话生效，保存在本机。要重新跟随设置，点击「恢复默认模型」。

在行首输入 `/` 查看命令和可用技能。`/smart` 可开关智能选 Skill。也可以输入技能名称手动选择，最多同时选 4 个。点击输入框上方的技能标签即可移除。

### 使用番茄钟小窗

在首页的「专注番茄钟」选择 15、25 或 45 分钟，开始专注后会弹出可拖动的置顶小窗。关闭小窗后倒计时继续，点击顶部剩余时间或首页卡片的浮窗按钮即可重新打开。专注结束后可以手动开始 5 分钟短休。

## 仓库结构与参与开发

```text
knowstar/
├── agents/                      # 9 大专职智能体配置 (agent.yaml 状态机/RBAC + zh-CN/en-US 双语提示词)
├── apps/desktop/
│   ├── public/                  # 智星 KnowStar 矢量主图标 (logo.svg) 与静态资产
│   ├── src/                     # React 19 + TypeScript 前端 (14 条路由、液态毛玻璃组件、学习与科研工作台)
│   └── src-tauri/               # Rust 核心引擎 (SQLite 数据库架构 v17、agent_loop、epistemic 守卫、自定义协议与导出)
├── docs/brand/assets/           # 品牌横幅与架构说明矢量图资产
├── packages/interactive-templates/ # 知识点级交互式微组件沙箱模板
├── scripts/                     # 导出二进制拉取 (fetch-export-bins.py) 与 4x 超采样桌面图标生成校验管线 (generate_icons.py)
├── sidecar/                     # Python 3.12 JSON-RPC 算力进程（PDF 解析和本地向量化）
├── skills/                      # 34 个 Skills：builtin/ (14 学习)、research/ (8 科研)、community/ (12 社区精选) 与 _shared/
└── tests/e2e/                   # 跨栈三方契约审计、8 套前端离线 E2E、Rust E2E 与 Sidecar E2E 测试套件
```

```bash
# 运行全套静态检查、单元测试与跨栈契约校验
pnpm ipc:check
pnpm lint && pnpm typecheck && pnpm test
cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
uv --directory sidecar run pytest -v
uv --directory sidecar run pytest -c ../tests/e2e/pytest.ini ../tests/e2e/contracts -v
```

| 扩展方向 | 入口位置 |
|---|---|
| 新增或调整专职智能体 | 在 `agents/<id>/` 编写 `agent.yaml` 与双语提示词，挂载至 `apps/desktop/src-tauri/src/agents/registry.rs` 并同步 `tests/e2e/contracts/test_contracts.py` |
| 新增黑板表或 Tauri IPC | SQLite 迁移位于 `apps/desktop/src-tauri/migrations/`。修改 Rust 命令或输入类型后，运行 `pnpm ipc:sync` 并检查生成结果，再用 `pnpm ipc:check` 校验命令与前端参数。 |
| 编写或导入新 Skill | 在 `skills/{builtin,research,community}/` 添加 `skill.yaml` / `SKILL.md`，或直接在应用内「Skills 管理器」创建并导出 `.ksskill` |
| 重新生成桌面应用图标 | 安装前端依赖后，编辑 `apps/desktop/public/logo.svg` 并执行 `uv run --with pillow python scripts/generate_icons.py`，仅校验时加 `--verify` |

开发规范与双语 i18n 键值对齐要求详见 [CONTRIBUTING.md](CONTRIBUTING.md)。

<p align="center">
  <a href="https://star-history.com/#zhaoxc857/Knowstar&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date&theme=dark" />
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" />
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" width="640" />
    </picture>
  </a>
</p>

## 开源许可

本项目基于 [**AGPL-3.0**](LICENSE) 许可证开源；第三方开源软件署名及授权信息见 [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md)，12 个社区精选 Skills 的逐项上游署名与许可声明见 [skills/community/THIRD_PARTY_NOTICES.md](skills/community/THIRD_PARTY_NOTICES.md)。

### 致谢

桌面端自定义动态壁纸、Wallpaper Engine 本地工坊联动与失焦省电交互灵感参考了 [dsh-wallpaper-engine](https://github.com/elysia395/dsh-wallpaper-engine)（MIT），由智星基于 Tauri 2 `ks-media://` 协议与 React 独立实现。
