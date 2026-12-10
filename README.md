<p align="center">
  <img src="docs/brand/assets/knowstar-banner.svg" alt="智星 KnowStar" width="100%">
</p>

<h1 align="center">智星 KnowStar</h1>

<p align="center">
  <b>面向深度求知与实证科研的桌面认知运行时，让每一次思考与落笔都有据可查。</b><br>
  <sub>启发不剧透 · 发散有边界 · 落笔有溯源 · 核查零写权</sub>
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases"><img src="https://img.shields.io/badge/Desktop-Tauri%202%20%C2%B7%20Rust-24C8DB?logo=tauri&logoColor=white" alt="Tauri 2"></a>
  <a href="https://react.dev/"><img src="https://img.shields.io/badge/UI-React%2019%20%C2%B7%20Liquid%20Glass-61DAFB?logo=react&logoColor=111827" alt="React 19"></a>
  <a href="#九曜星图"><img src="https://img.shields.io/badge/Agents-9%20RBAC%20%E4%B8%93%E8%81%8C%E6%99%BA%E8%83%BD%E4%BD%93-6366F1" alt="9 Specialized Agents"></a>
  <a href="#双环认知运行时是怎么工作的"><img src="https://img.shields.io/badge/Blackboard-SQLite%20WAL%20%C2%B7%20FTS5-003B57?logo=sqlite&logoColor=white" alt="SQLite WAL"></a>
  <a href="sidecar/pyproject.toml"><img src="https://img.shields.io/badge/Sidecar-Python%203.12%20%C2%B7%20ONNX-3776AB?logo=python&logoColor=white" alt="Python 3.12 Sidecar"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-34A853" alt="License: AGPL-3.0"></a>
</p>

<p align="center">
  <a href="#安装"><b>安装</b></a> ·
  <a href="#双环认知运行时是怎么工作的"><b>原理</b></a> ·
  <a href="#实证"><b>实证</b></a> ·
  <a href="#九曜星图"><b>九曜星图</b></a> ·
  <a href="#更多能力"><b>能力</b></a> ·
  <a href="CONTRIBUTING.md"><b>开发</b></a>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <b>中文</b> · <a href="README.en.md">English</a>
</p>

<p align="center">
  <img src="docs/brand/assets/readme-compare.svg" alt="收尾对比。左：普通文档聊天框工具直接续写伪造的 DOI 与 94.8% 准确率，声称可以直接放进论文。右：智星在 Grounded 强约束轨下由确定性守卫与零写权限审计员给出 RED 拦截幽灵引文和无源数字，绑定本地文献 chunk 与 SHA-256 实验事实后才给出 GREEN。" width="100%">
</p>

模型的**表达流畅度**不等于它的**知识可靠性**。把同一套大模型权重直接放进学习或科研对话框，它会顺手给出完整答案剥夺学习者的主动提取过程，会在跨周的课题推进中遗忘早期假设与数据集约束，更会在撰写综述与实验分析时顺滑地编造出并不存在的 DOI、页码和显著性指标，最后留下一句「章节已写好，可以直接投稿了」。

**智星（KnowStar）** 是一个基于 **Rust (Tauri 2) + React 19 + Python ONNX Sidecar** 构建的本地优先（Local-First）学习与科研桌面运行时。它在概率大模型与本地知识资产之间建立了一层**双环认知与认识论执行环境**，把研究假设、文献证据、数据集冻结规范、实验事实、认知掌握度与工具权限从脆弱的聊天历史中剥离出来，交由本地 SQLite 账本与 Rust 内核持续接管：

* **状态账本外部化**：科研侧由 **8 表 SQLite 科研黑板**（研究宪章、PRISMA 筛选、证据矩阵、数据集规格、SHA-256 实验事实库、实验消融计划、分节手稿、声明审计）持有全生命周期真相；学习侧由 **`learning_evidence` 认知掌握度引擎** 与 FSRS 排程器追踪前置依赖与时间衰减，不依赖模型「自己记得」。
* **发散与严谨分轨的认识论契约**：运行时原生区分 `Exploration`（发散探索轨）与 `Grounded`（证据强约束轨）——头脑风暴与选题期鼓励大胆推演并自动挂牌 `[待验证假设]`、拦截假 DOI；综述与手稿期强制每处引文解析至在库文献、每个实验指标溯源至 `result_fact` 台账。
* **撰写、校验、审计物理分离**：`manuscript-drafter` 负责预灌注起草与不变量守恒润色；Rust 零 Token Linter 执行确定性结构与数值扫描；独立的 `claim-citation-auditor` 在空白上下文中核查原文蕴含关系，且在 RBAC 层被剥夺全部正文写入与记忆修改权限。

<table>
  <tr>
    <td align="center" width="25%"><b>−79.9%</b><br><sub>前端首屏主包体积收敛<br>2,292 kB → 461 kB</sub></td>
    <td align="center" width="25%"><b>2,800×</b><br><sub>SHA-256 内容哈希缓存<br>PDF 重复解析实测加速</sub></td>
    <td align="center" width="25%"><b>9 曜 + 33 技</b><br><sub>硬隔离 RBAC 专职智能体<br>与可编排本地 Skills</sub></td>
    <td align="center" width="25%"><b>1,399 项</b><br><sub>跨层单测、契约审计<br>与里程碑 E2E 规范用例</sub></td>
  </tr>
</table>

> [!NOTE]
> 智星坚持 **100% 本地优先（Local-First）**：所有课件、论文全文、`bge-m3` 向量索引、科研黑板与跨会话记忆均存储于本机 SQLite（WAL 模式）；各服务商 API Key 仅写入操作系统原生钥匙串，零明文落盘、零云端遥测。

## 目录

- [安装](#安装)
- [第一个任务](#第一个任务)
- [双环认知运行时是怎么工作的](#双环认知运行时是怎么工作的)
- [实证](#实证)
- [九曜星图](#九曜星图)
- [更多能力](#更多能力)
- [支持的模型](#支持的模型)
- [权限与安全](#权限与安全)
- [参与开发](#参与开发)
- [许可证](#许可证)

## 安装

<table>
<tr>
<td width="50%" valign="top">

**从源码运行开发环境**（推荐开发者与科研定制）

```bash
pnpm install
cd sidecar && uv sync && cd ..
pnpm dev
```

首次启动会自动打开三步引导向导：配置任意模型服务商 API Key（默认支持 DeepSeek）并测试连通性，即可进入工作台。

</td>
<td width="50%" valign="top">

**构建原生桌面安装包**（打包内置 Python Sidecar）

```bash
pnpm build
```

产物位于 `apps/desktop/src-tauri/target/release/bundle/`：

- Windows 10 / 11：NSIS `-setup.exe` / `.msi`（WebView2）
- macOS 12+：`.dmg` / `.app`（Apple Silicon & Intel）
- Linux x86_64：`.AppImage` / `.deb`

</td>
</tr>
</table>

> [!WARNING]
> **本地开发环境版本门槛**：源码开发需满足 **Node.js ≥ 22**、**pnpm ≥ 10**、**Rust stable** 以及 **Python 3.12 + [uv](https://docs.astral.sh/uv/)**。
> Sidecar 首次运行 `uv sync` 时会拉取 `pymupdf`、`rapidocr` 与 `onnxruntime` 依赖；若需导出 DOCX 或复杂格式转换，建议本机 PATH 中可选安装 Pandoc / LibreOffice。

<details>
<summary><b>各桌面平台运行与外观引擎说明</b></summary>

- **Windows**：窗口渲染基于系统 WebView2，`ks-media://` 流媒体协议通过 `http://ks-media.localhost` 提供 HTTP `206 Partial Content` 分片视频流；若本机安装了 Steam 版 **Wallpaper Engine**，可在「设置 → 外观与主题」一键扫描 `workshop/content/431960` 工坊目录直连动态壁纸。
- **macOS**：首次运行未公证的自编译 `.app` 包如遇 Gatekeeper 拦截，拖入「应用程序」后执行 `xattr -cr /Applications/KnowStar.app` 即可；API 密钥存放于 macOS Keychain。
- **Linux**：需安装 `libwebkit2gtk-4.1`、`libgtk-3` 与 Secret Service 钥匙串后端（如 `gnome-keyring` 或 `kwallet`）。窗口失焦或最小化时，液态毛玻璃动态极光与视频壁纸均会自动暂停解码以节省电量。

</details>

## 第一个任务

不论用于课程攻关还是课题研究，建议先用最小闭环感受智星的「状态驱动」工作方式：

```text
〉 学习流：新建课程 → 拖入一份 PDF 课件 → 在「预习」生成摸底诊断 → 唤起 socratic-coach 进行防剧透启发问答
〉 科研流：新建科研课题 → ① 检索并纳入 5 篇核心文献 → ② 与 research-design-advisor 收敛研究宪章 → ⑤ 分节起草并运行独立引文审计
```

任务执行过程中与完成后，重点看三处运行时面板：

| 看哪里 | 看什么 |
|---|---|
| **顶栏认识论轨道胶囊** | 当前处于 `Exploration`（发散探索轨，自动挂牌 `[待验证假设]` 并清洗假标识）还是 `Grounded`（证据强约束轨，零无源引文与数值）及实时校验报告 |
| **五阶段科研黑板台账** | 课题顶部的阶段 KPI 与 8 张持久化表：PRISMA 纳排理由、处于 `frozen` 冻结保护的数据集 Schema、带 SHA-256 指纹的 `result_fact` 以及逐句审计状态 |
| **三级记忆与任务抽屉** | `AgentMemoryModal` 中按 `global` / `course` / `research_project` 沉淀的关键假设与薄弱点画像；`TaskDrawer` 中支持断点续跑的异步步骤与 Token 配额账单 |

## 双环认知运行时是怎么工作的

<p align="center">
  <img src="docs/brand/assets/readme-pipeline.svg" alt="智星双环流水线：多源输入写入 SQLite 科研黑板与认知掌握度账本，绑定九曜 RBAC 白名单与冻结前缀提示词进入 AgentLoopRuntime；经过 preHydrate、prefixFreeze、rbacToolExec、historyCompact、epistemicGuard 五个阶段，内环是模型推理，外环是 Rust 确定性监督；最终经独立审计门分级输出并沉淀到三级记忆。" width="100%">
</p>

通用大模型在长周期学术与学习任务中存在两种典型的结构性退化：**Epistemic Drift（认识论漂移）**——随着上下文拉长，早期未经证实的猜想在后续轮次被模型当作既定事实引用，甚至衍生出逼真的虚假 DOI 与实验数字；以及 **Spoiler Collapse（剧透坍缩）**——面对学习者的求助，RLHF 的“讨好先验”驱使模型直接倾倒最终答案，摧毁主动回忆所需的认知摩擦。单靠堆砌系统提示词无法根治这两类退化，因为提示词本身只是概率上下文的一部分。

智星的做法是在模型概率推理之外套上一层 **Rust 确定性监督外环**。模型在内环负责联想、追问、归纳与行文；Rust 运行时在外环持有账本、裁剪工具、锁定前缀并校验每一个标识符与数值：

```text
内环 · 模型概率认知  inquire → hypothesize → synthesize → draft → explain
外环 · Rust 确定性监督  hydrate → freeze_prefix → rbac_gate → compact_pairs → epistemic_verify → commit / scrub / reject
```

| 层 | 机制 | 作用 |
|---|---|---|
| 1 · 状态预灌注 (`preHydrate`) | 按智能体声明从 SQLite 读取宪章、证据摘要、掌握度与三级记忆 | 把长周期状态从聊天记录迁出，避免多轮对话遗忘核心约束 |
| 2 · 前缀冻结 (`prefixFreeze`) | `messages[0]` 严格锁定静态指令与确定性工具序，动态契约退居 `messages[1]` | 零时间戳污染，最大化主流大模型服务端 KV-Cache 前缀命中率 |
| 3 · 硬隔离 RBAC 与状态锁 | 编译期/运行期工具白名单 + 数据集 `frozen` 锁 + `boundFactCodes` 存在性核验 | 物理阻断越权写操作；已冻结的数据集基线禁止智能体静默篡改 |
| 4 · 双轨后置守卫 (`epistemicGuard`) | `epistemic.rs` 正则与 AST 级扫描正文 DOI、`[[cite:...]]`、`\cite{}` 与实证数值 | 对照本地库与当轮工具真实输出，清洗幻觉标识或阻断无源实证断言 |

<details>
<summary><b>双轨认识论协议对照：发散探索轨 vs 证据强约束轨</b></summary>

| 维度 | `Exploration` 发散探索轨（默认用于阶段 ①–③） | `Grounded` 证据强约束轨（默认用于阶段 ④–⑤） |
|---|---|---|
| **设计目标** | 保护早期科研的跨学科直觉、反直觉猜想与新架构构思，不因严苛规则扼杀灵感 | 确保实验解读、综述与论文正文的每一处引用和每一个数字都经得起同行评审溯源 |
| **假设表达规范** | 允许提出尚未验证的机制推演，后置守卫自动校验并补齐 `[待验证假设]` / `[Hypothesis]` 标记 | 未完成的实验必须标注 `[TBD]` 或绑定 `pending` 事实占位符，严禁猜测数值或显著性 |
| **标识符与数值门禁** | 比对本地 SQLite 与当轮 `tool_trace`，发现伪造 DOI 或不存在的 `chunkId`/`factCode` 立即脱敏拦截为 `[拦截未核实标识]` | 强制所有引文解析至在库有效记录、所有 `{{fact:N###}}` 处于 `observed` 状态，并扫描定量句子中的游离无源数字 |

</details>

## 实证

### 首屏分包与多级内容哈希缓存

<p align="center">
  <img src="docs/brand/assets/readme-evidence-chart.svg" alt="左：前端主入口 JS 从 2,292.1 kB 降至 461.3 kB（-79.9%），Gzip 从 650.2 kB 降至 128.7 kB（-80.2%）。右：Python Sidecar SHA-256 内容哈希缓存在数字 PDF 解析上提速 2,800.7 倍，扫描件 OCR 提速 1,753.9 倍，视觉图像预处理提速 363.8 倍，bge-m3 批量向量化提速 248.5 倍。" width="100%">
</p>

桌面科研工作台重度依赖 PDF 渲染（`pdfjs-dist`）、公式排版（`katex`）、流程图（`mermaid` / `elk`）与引文图谱（`cytoscape`）。智星将除首页外的 **12 条业务路由全部改造为可预热懒加载（`preloadRouteForPathname`）**，并将 `pdfjs-dist` 从顶层静态依赖剥离为按需异步 Vendor Chunk；同时在 Rust 与 Python Sidecar 之间建立覆盖解析、OCR、视觉缩放、向量化与 7 源学术检索的多级缓存管线：

| 实测指标（Windows x64 · Vite 8.4 · Python 3.12 + ONNXRuntime） | 改造前基线 | 当前实测值 | 变化幅度 |
|---|---|---|---|
| 前端主入口 JS 包体积（Raw / Gzip） | `2,292.08 kB` / `650.18 kB` | **`461.29 kB` / `128.67 kB`** | **−79.87% / −80.21%** |
| Sidecar 数字 PDF 解析延迟（SHA-256 缓存命中） | `711.51 ms` | **`0.254 ms`** | **2,800.7× 加速** |
| Sidecar 扫描件 PDF + RapidOCR 解析延迟（命中） | `928.15 ms` | **`0.529 ms`** | **1,753.9× 加速** |
| 高清图表视觉预处理（`2400×1600 → 1280px` JPEG 命中） | `113.02 ms` | **`0.311 ms`** | **363.8× 加速** |
| `bge-m3` INT8 ONNX 16 段文本向量化（长度排序批处理 + 缓存） | `1,492.96 ms` | **`6.009 ms`** | **248.5× 加速** |

### 存储、并发与流式帧率优化

* **SQLite 低延迟事务底座**：启用 `WAL + synchronous=NORMAL + temp_store=MEMORY + cache_size=-32000 + mmap_size=256MB` 及高频复合索引；RAG 混合检索内置基于资料指纹（`updated_at + chunk_count + total_text_len`）自动失效的 `HybridSearchCache`，零陈旧命中。
* **7 源学术联邦检索 Single-Flight 合并**：并发相同的检索请求通过 `INFLIGHT_SEARCHES`（`OnceCell` + RAII Drop 清理守卫）自动共享单次上游飞行请求，杜绝重复打满外部学术 API 速率配额。
* **首包零延迟的 60fps 流式推送**：`tutor/stream.rs` 在首个有效推理/正文分片到达时 **0ms 立即直通推送**，随后的高频碎 Token 按 **16ms 时间窗（或 256 字节阈值）帧合并** 推送前端，彻底消除长文流式渲染抖动。
* **工具配对无损历史折叠**：当多轮智能体会话超过 14 条消息或 48,000 字符时，`compact_agent_history` 自动保留首部前缀与尾部活跃窗口，在严格校验 `Assistant(tool_calls) ↔ Tool(tool_call_id)` 成对邻接不变量的前提下将中间工具轮次折叠为确定性摘要，杜绝跨服务商 `HTTP 400` 工具协议报错。

### 工程与验证防线

全仓当前通过 **`477` 项 Rust 核心测试**（开启 `cargo clippy --all-targets -- -D warnings` 严格零警告）、**`236` 项前端 Vitest 单元测试**、**`51` 项 Python Sidecar 测试**、**`38` 项跨栈三方静态契约审计**（自动校验全部 Rust `#[tauri::command]` ↔ `lib.rs` 注册表 ↔ TypeScript IPC 封装 ↔ `zh-CN`/`en-US` 双语键值与占位符 ↔ 9 智能体清单 100% 等价）、**`57` 项 Sidecar JSON-RPC 集成测试**、**`168` 项前端离线 E2E 视图测试（8/8 配置全绿）**，以及 **`597` 项里程碑 E2E 规范用例**。

## 九曜星图

<p align="center">
  <img src="docs/brand/assets/readme-star-map.svg" alt="智星九曜专职智能体星图：中央为太一星核（SQLite 8 表科研黑板、掌握度证据与三级记忆），左翼为三垣求知星（启明 socratic-coach、问津 feynman-examiner、析微 misconception-diagnostician），右翼为六曜实证科研星（巡天 literature-scout、定盘 research-design-advisor、筑基 dataset-architect、格物 experiment-analyst、执笔 manuscript-drafter、司宪 claim-citation-auditor）。" width="100%">
</p>

智星不把所有诉求塞进一个全能角色，而是将认知学习与实证科研拆解为围绕中央 **SQLite 状态星核** 运转的 **九曜专职智能体**。每一颗星拥有独立的 YAML 有限状态机、双语提示词契约、专属预灌注器（Pre-Hydrators）与硬隔离工具白名单——负责写正文的智能体改不了审计结论，负责做审计的智能体连一个标点符号的正文写权限都没有。

<details>
<summary><b>展开九曜专职智能体完整权限与门禁矩阵</b></summary>

| 星位 | 智能体 ID | 领域 / 阶段 | 核心机制与硬隔离 RBAC 边界 |
|---|---|---|---|
| **启明** | `socratic-coach` | 学习 · 启发解题 | 四阶防剧透脚手架（概念澄清 → 卡点定位 → 局部提示 → 结构复盘），读取掌握度动态抑制过早揭晓答案 |
| **问津** | `feynman-examiner` | 学习 · 反向答辩 | 扮演挑剔的跨界听众质询概念边界与跨场景迁移，通过答辩后方可写入高权重 `learning_evidence` |
| **析微** | `misconception-diagnostician` | 学习 · 临床诊错 | 剥离表面粗心与深层概念谬误（`flawed_rule` vs `invariant_rule`），**必须实测通过确定性变式题**方可闭环销账 |
| **① 巡天** | `literature-scout` | 科研 · 选题与文献 | 7 源并发检索 + 双向引文滚雪球 + 人机协同 PRISMA 筛选台账写入，禁止直接修改研究宪章或手稿 |
| **② 定盘** | `research-design-advisor` | 科研 · 定方向与宪章 | 苏格拉底式研究问题聚焦、可证伪假设树构建、研究宪章补丁提议（`propose_charter_patch`）与红队方法论挑刺 |
| **③ 筑基** | `dataset-architect` | 科研 · 数据集构建 | 数据源溯源与许可核查、标注 Schema 与一致性指标、分层/时序划分与数据泄漏审查；受黑板 `frozen` 冻结锁硬约束 |
| **④ 格物** | `experiment-analyst` | 科研 · 实验与实证 | 算力公平基线矩阵、组件消融与统计显著性规划；所有实证解读强制核验并绑定 `result_fact`（`{{fact:N###}}`） |
| **⑤ 执笔** | `manuscript-drafter` | 科研 · 分节手稿 | 预灌注全阶段黑板产物起草章节，学术润色受确定性不变量守卫保护（严禁增删引文锚点、公式与已绑定实验数值） |
| **⑤ 司宪** | `claim-citation-auditor` | 科研 · 独立声明审计 | 零 Token Rust Linter + 空白上下文 `Reasoner` 蕴含核查；**物理零正文写权限、零记忆写入权限** |

</details>

## 更多能力

| | |
|---|---|
| **五阶段实证科研台** | 课题详情页聚焦「① 选题与文献 → ② 定方向（宪章）→ ③ 数据集构建 → ④ 实验与事实 → ⑤ 写作与审计」五步渐进导航，每阶段顶部内置 KPI 胶囊、认识论轨道切换与一键专职智能体唤醒 |
| **7 源检索与 Zotero 互通** | 并发检索 arXiv、DBLP、OpenAlex、Semantic Scholar、Crossref、PubMed、bioRxiv/medRxiv；支持 DOI/arXiv 直达、`.bib`/`.ris`/Zotero 本地目录导入，以及 BibTeX、RIS、APA 7th、GB/T 7714-2015 引文导出 |
| **50 篇综述与盲审模拟** | Map-Reduce 横向对比矩阵（`compare-matrix`，支持 CSV/MD/DOCX/PDF 导出）与双引用综述最高扩展至 50 篇论文；内置 3 审稿人并行 `peer-review` + Area Chair 元审稿、Rebuttal 模拟、复现性核查清单与本地 2-hop 引文图谱 |
| **纯净学习计划首页与五阶学习** | 首页纯粹聚焦今日排程任务（Today's Tasks）与跨课程学习计划（Study Plans）；课程与单文件工作区完整覆盖预习、三档讲义学习、Rubric 主观题批改与申诉、拍照 OCR 错题集、FSRS 闪卡与 `transfer-challenge` 跨概念找茬 |
| **上下文 AI 助教** | 基于 `bge-m3` + FTS5 混合 RAG 与掌握度防剧透感知的流式问答抽屉与独立游乐场，覆盖课程、学习计划、资料、知识点、错题、产物、论文与科研课题八大作用域，支持可点击页码引用跳转 |
| **Skills 管理器** | 内置 13 个学习 Skills、8 个科研 Skills 与 12 个社区精选开源 Skills（共 33 项），支持启用/禁用切换、可视化与 YAML 双模自定义编辑器，以及标准 **`SKILL.md`** 与 `.ksskill` 包导入导出 |
| **iOS 26 液态毛玻璃与动态壁纸** | 全站统一三层动态折射液态毛玻璃 Token、7 套主题预设与顶栏快捷外观浮窗（Quick Appearance HUD）；支持本地 `.mp4`/`.webm` 视频壁纸、Steam **Wallpaper Engine** 工坊目录扫描与窗口失焦智能省电暂停，零 Agent Token 开销 |
| **三级跨会话记忆账本** | SQLite `agent_memories` 按 `global`、`course`、`research_project` 隔离存储假设、数据集规范、薄弱点与偏好，支持置顶、编辑、检索召回与一键清理未置顶项 |
| **顶会 LaTeX 与多格式导出** | 支持导出 **CS 顶会（NeurIPS / ICLR / ACL / IEEE）LaTeX + BibTeX `.zip` 源码工程包**、Typst 参考文献排版 PDF、Pandoc DOCX、Markdown、Anki（`.apkg` / `.csv`）及思维导图（HTML / XMind / OPML） |

## 支持的模型

默认开箱支持 **DeepSeek**，同时原生兼容 **Anthropic Claude**、**Google Gemini**、**OpenAI** 以及任意 **OpenAI 兼容端点**（Ollama、vLLM、LM Studio、OpenRouter、SiliconFlow 等本地或云端服务）。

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

系统支持按职责四路分流绑定模型：**`Main`**（主力生成与交互）、**`Reasoner`**（深度推理、实验归因与独立空白上下文引文蕴含核查）、**`Fast`**（高频轻量摘要与分类）与 **`Vision`**（课件图表与拍照错题理解），并在侧栏实时展示配额与多服务商费用估算。

## 权限与安全

智星在架构底层内置六道硬性安全边界，不因模型提示词被诱导而失效：

| | |
|---|---|
| **智能体硬隔离 RBAC** | 工具调用在 `ToolRegistry` 层按智能体 `allowed_tools` 强制鉴权；`claim-citation-auditor` 物理无任何正文修改工具，`SaveAgentMemoryTool` 禁止跨作用域提权写入 |
| **数据集 `frozen` 冻结锁** | 一旦数据集规格被标记为 `frozen`（已冻结基线），智能体工具 `upsert_dataset_spec` 将无条件拒绝覆写并返回非变异告警，仅允许人类研究者在界面显式解冻 |
| **`ks-sandbox://` 零权限沙箱** | 知识点交互式 HTML 微组件运行于独立自定义协议源 `ks-sandbox://`，`capabilities/default.json` 严格赋予其零 Tauri IPC 通信权限与封闭 CSP |
| **`ks-media://` 防路径穿越** | 本地视频与 Wallpaper Engine 工坊流媒体每次请求均执行 URL 解码校验、`Component::ParentDir` 拦截与二次 `canonicalize` 目录前缀包含核验（防 TOCTOU 符号链接逃逸），自动跳过可执行 `application` 壁纸 |
| **SSRF 防护与逐跳 DNS 固定** | 开放获取（OA）学术 PDF 下载器对初始 URL 与每一次 HTTP 重定向执行主机解析校验，严禁访问环回、链路本地及私有网段 IP |
| **系统钥匙串零明文落盘** | 所有服务商 API Key（含 Semantic Scholar 密钥）均存储于操作系统原生凭据保险库（Windows Credential Manager / macOS Keychain / Linux Secret Service），SQLite 仅保存非敏感元数据 |

## 参与开发

```bash
pnpm --dir apps/desktop lint && pnpm --dir apps/desktop typecheck
pnpm --dir apps/desktop test                                                  # 前端 Vitest 单元测试
cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml                  # Rust 核心引擎全量测试
uv --directory sidecar run pytest -v                                          # Python Sidecar 解析与缓存测试
uv --directory sidecar run pytest -c ../tests/e2e/pytest.ini ../tests/e2e/contracts -v
```

| 想做什么 | 从哪里开始 |
|---|---|
| 新增或调整专职智能体 | 在 `agents/<id>/` 编写 `agent.yaml` 状态机与 `prompts/{zh-CN,en-US}.md.j2`，于 `apps/desktop/src-tauri/src/agents/registry.rs` 编译期挂载，并同步 `tests/e2e/contracts/test_contracts.py` |
| 添加智能体工具或黑板表 | SQLite 迁移放 `apps/desktop/src-tauri/migrations/`，工具实现在 `src-tauri/src/tools/`，Tauri 命令需保持 Rust `#[tauri::command]`、`lib.rs` 与 `apps/desktop/src/lib/*.ts` 三方严格对齐 |
| 扩展内置或自定义 Skill | 在 `skills/{builtin,research,community}/` 添加 `skill.yaml` 或标准 `SKILL.md`；用户端也可直接在应用内「Skills 管理器」可视化创建与导出 `.ksskill` |
| 重生成全平台品牌图标 | 修改母版 `apps/desktop/public/logo.svg` 后运行 `uv --directory sidecar run python ../scripts/generate_icons.py --verify`（4× 超采样生成并校验全部 50 项桌面/移动图标） |

完整的仓库约定、双语 i18n 键值对齐规范（所有用户可见文案必须同步写入 `zh-CN.json` 与 `en-US.json`）及提交流程请参阅 [CONTRIBUTING.md](CONTRIBUTING.md)。

<p align="center">
  <a href="https://star-history.com/#zhaoxc857/Knowstar&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date&theme=dark" />
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" />
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=zhaoxc857/Knowstar&type=Date" width="640" />
    </picture>
  </a>
</p>

## 许可证

本项目采用 [**AGPL-3.0**](LICENSE)（GNU Affero General Public License v3.0）开源。第三方开源依赖与内置社区精选 Skills 的原始署名及许可证声明详见 [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md)。

### 致谢

桌面端「iOS 26 液态毛玻璃、动态视频壁纸与本地 Wallpaper Engine 工坊扫描省电引擎」的外观交互设计参考了 [@elysia395](https://github.com/elysia395) 开源的 [dsh-wallpaper-engine](https://github.com/elysia395/dsh-wallpaper-engine)（MIT），相关 Rust `ks-media://` 流媒体协议、工坊目录解析器与 React 渲染层均为智星独立实现，未引入上游源码；双环认知运行时文档呈现致敬 [Tianshu-harness](https://github.com/Primordial-Order/Tianshu-harness)。
