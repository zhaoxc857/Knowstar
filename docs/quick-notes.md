# 随手笔记开发与验收记录

## 决策和接入点

随手记与阅读器页码同步、批注和助教对话共用当前资料的上下文。为支持按资料连续写入及版本校验，笔记和来源单独存储，保留历史迁移，复用 SQLite、备份、Tauri 和 React Markdown / KaTeX。笔记读写无需云端或模型调用。

- N1 在 features/quickNotes 内实现非模态窗口、编辑器和按资料隔离的保存队列。由 MaterialReaderPage 提供阅读器状态，使用 AppShell 与 TutorDrawer 的可用空间。Ctrl/Cmd + Shift + N 未发现既有应用冲突。
- N2 在 LearningSpaceTabs 增加 /notes 路由。lib/quickNotesIpc.ts 对接 Rust，保存时以 revision 校验。引用固定于插入时的真实页码。
- N3 由 SelectionActionMenu、助教回答正文和 PDF/PPT 渲染层提供用户主动选取的内容。图片放入受控存储，随备份恢复并支持离线导出。
- N4 使用隔离的 KNOWSTAR_DATA_DIR 测试工作区验证升级、备份和恢复，记录实际执行的结果、剩余风险和平台范围。

## 实现与兼容说明

此变更基于 KnowStar 学习端 `main` 分支的 `ffaa39e`，应用版本号沿用 0.8.1，数据库从 v17 升至 v18。

| 阶段 | 主要入口和变化 |
| --- | --- |
| N1 | `apps/desktop/src/features/quickNotes/QuickNoteHost.tsx`、`quickNoteLayout.ts`、`useQuickNoteGestures.ts` 负责浮动、吸附、拖动、缩放、停靠、最小化和键盘焦点。`QuickNoteEditor.tsx` 与 `noteSession.ts` 按资料共享编辑会话，停止输入 500 毫秒或连续输入 3 秒后保存，失焦、切换资料和正常关闭触发写入。`main.tsx` 等待保存，失败时暂停退出。 |
| N2 | `ReaderQuickNotes.tsx` 固定插入时的阅读器页码，`NotesPage.tsx` 复用编辑器，支持中文搜索、筛选、跳转、回收站和恢复。`LearningSpaceTabs.tsx`、`app/router.tsx`、`app/AppShell.tsx` 接入学习中心和阅读器。`lib/quickNotesIpc.ts` 对接 `src-tauri/src/quick_notes/` 的读取、列表、保存、移入回收站、恢复、读取附件和导出。 |
| N3 | `SelectionActionMenu.tsx`、`noteSources.ts`、`PageCapture.tsx`、`NotePreview.tsx` 处理用户选区、AI 选段、当前课件区域裁剪、Markdown 和公式预览。附件仅从本笔记的已验证标识读取，导出时转成相对路径。正文保留 Markdown 源文，预览可点击页码，导出不依赖应用内协议。 |
| N4 | `src-tauri/migrations/0018_quick_notes.sql`、`src-tauri/src/db.rs`、`backup/mod.rs`、`quick_notes/tests.rs`、桌面端 Vitest 与 `tests/e2e/frontend/m4_views.test.tsx` 覆盖兼容、保存队列、冲突、布局、IPC 和回归。`locales/zh-CN.json` 和 `locales/en-US.json` 同步界面文案。 |

### 直接在便签上写

- 在阅读器打开随手记后，直接点击标题、正文、列表或 AI 摘录即可修改。正文保留粗体、公式、截图和页码的显示。点击右上角的眼睛可查看完整预览，点铅笔回到编辑处。无需打开“我的笔记”。
- 光标进入正文时，底栏显示加粗、列表和公式。选中文字按 `Ctrl+B` 可加粗或取消加粗。列表中按回车继续下一项。点击已有公式只展开这一条的公式源码，按回车或 Esc 恢复排版。页码和截图可跳转原页。
- `Ctrl+Z` 撤销，Windows 下 `Ctrl+Y` 或 `Ctrl+Shift+Z` 重做，`Ctrl+S` 立即保存。停止输入 500 毫秒后自动保存，持续输入时最多间隔 3 秒发起保存。调色、停靠、最小化和恢复共用一个编辑器，保留光标、滚动位置和本次编辑历史。双击浮窗顶部的拖动区可回到自动布局。
- 点标题栏的彩色圆环，拖动色相条和取色区，或输入十六进制色值（如 `#28304B`）。纸色实时更新，文字自动切换为深色或浅色。五个预设色随主题调整，自定义颜色保持原色。
- 色盘中的「背景不透明度」从 0%（全透明）到 100%（默认，不透明）可调，只影响纸面和标题栏的底色。文字、图片和工具按钮保持清晰。换色会保留不透明度，点「还原」可恢复打开色盘时的颜色和不透明度。点「完成」或按 Esc 收起色盘。两项设置在本机按资料分别记住，阅读器和「我的笔记」共用，不计入笔记修订。
- `LiveNoteEditor.tsx` 按需加载 CodeMirror 6。`noteMarkup.ts` 和 `noteWidgets.ts` 处理行内排版和交互，KaTeX 渲染公式，截图只读取当前笔记的本地附件。`noteLinks.ts` 在编辑会话内映射引用，保存、恢复和导出仍沿用同一份 Markdown 及原有来源记录。手动插入页码时使用光标或选区末尾，截图和摘录追加到正文末尾。

### 阅读器及助教联动

- `features/reader/PdfViewer.tsx` 用实测页面尺寸同步缩放占位和当前页面，处理横向课件首次定位与连续滚动。`MaterialReaderPage.tsx`、`stores/tutorDrawerStore.ts` 让当前资料的助教跟随阅读页。已打开的其他资料或课程对话不会自动换成新资料，可点新资料上的“问 AI 助教”切换。
- 画笔和荧光笔的近直线笔画停留约 400 毫秒时自动拉直，保持按下可以微调终点。`AnnotationColorPicker.tsx` 提供预设和自选颜色，`materials/annotations.rs` 校验持久化颜色。文字高亮去掉常驻边框。
- `features/tutor/`、`features/playground/PlaygroundPage.tsx` 和 `src-tauri/src/tutor/` 共享撤回、编辑重发、重试、重新生成、复制、停止和会话更名。修改旧轮次会提示后续历史受影响。后端校验会话、最后一条消息及生成状态。撤回回填问题、原页和选段，已有会话的输入草稿只在该次应用运行期间保留。旧版对话缺少的页码不会凭空补齐。已摘入笔记的文字保留快照，重新载入时会标记已移除的来源。

### 升级、备份与回退说明

首次打开旧库会从 v17 升到 v18。新增 `learning_quick_note`、`learning_quick_note_ref`、`learning_quick_note_attachment`，给 `tutor_message` 增加可空的 `target_page` 与 `finish_reason`。未改动已发布迁移。资料保存独立快照，删除来源或回收笔记不会级联删除正文。已移除的正文内链暂时保留来源记录，便于撤销。

正式笔记保存在工作区 SQLite，PNG 在 `materials/quick-notes` 下。恢复草稿按工作区、资料和写入会话分开，依赖 WebView 本地存储容量。保存报错时可重试或复制正文。版本冲突时可在保留草稿后载入新版本。强制终止或断电只保证已写入的版本。单篇导出纯文字为 `.md`，含图为 `.zip` 内的 `note.md` 和 `assets/`。

升级前应保留关闭应用后的完整旧工作区副本。当前客户端能恢复本地加密备份 v1 和 v2，远端 v1 快照在模拟 S3 服务上验证。正式工作区备份包含数据库和附件，未保存的 WebView 草稿不在其中。回退时保留当前工作区，使用升级前副本配套旧客户端。旧客户端直接打开 v18 未验证。

## Windows 本地验收记录

以下是接入便签直接编辑前的验收结果，命令均从仓库根目录运行并通过。专项测试与全量测试重叠，不重复计数。直接编辑的复测结果见文末。

| 命令 | 结果 |
| --- | --- |
| `pnpm lint`、`pnpm typecheck` | 桌面端和交互模板均通过 |
| `pnpm ipc:check` | Rust、注册表与 TypeScript 侧 149 条命令一致 |
| `$env:VITEST_MAX_WORKERS=5; pnpm test` | 桌面端 70 个文件 491 项，交互模板 4 个文件 45 项 |
| `pnpm --dir apps/desktop exec vitest run --config ../../tests/e2e/vitest.config.ts --maxWorkers=3 --testTimeout 20000` | 7 个文件 159 项，前端集成使用模拟 IPC |
| `cargo test -p knowstar --lib` | 749 项通过，默认跳过 `backup::tests::profile_local_backup_memory` |
| `cargo test -j 1 -p knowstar --lib -- quick_notes db::tests backup:: --test-threads=2` | 50 项通过，1 项默认跳过，包含 6 项随手记测试 |
| `cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings` | 通过 |
| `cargo test --locked -p knowstar --test backup_real_file -- --ignored --nocapture` | 1 项通过，使用 568,456,694 字节本地 ONNX 文件验证生产加密参数下的 v2 备份、检查、恢复、安全副本和重开 |
| `pnpm --dir apps/desktop tauri build --debug --bundles nsis` | 生成 `target/debug/bundle/nsis/KnowStar_0.8.1_x64-setup.exe`，55.47 MiB。构建有样式源映射、链接器及配置兼容性提示 |

### 测试范围与数据

- 使用隔离的 `KNOWSTAR_DATA_DIR` 和 WebView2 数据目录。旧版生成 v17 测试库，加入 8 页横向 PDF、旧书签、PPTX 和已生成的 8 张幻灯片图与备注、助教历史。保留 `v17-with-samples.db`，通过新程序打开测试副本。`upgrade-test` 用于升级和正常重启，`concurrent-test` 是升级库的另一份副本，专用于故障、并发和撤回验证。
- 使用包含前端资源的 `target/debug/knowstar.exe` 。除 AT-18 后半程的本机回环测试外，无需配置模型。回环测试用本机 HTTP 服务返回固定的流式文本，经过实际 Rust 请求、事件、SQLite 和 WebView2。没有使用真实账号，也未向云端发送课件或笔记。
- 下表的 `passed` 只覆盖对应验证内容。标注 `not-tested` 的部分仍需单独验证。截图文件与验收记录一同在本地交付，不把工作区数据库或截图纳入代码仓库。

| 编号 | 结果 | 验证及边界 | 截图 |
| --- | --- | --- | --- |
| AT-01 | passed | 1920×1080 下打开、最小化、恢复和停靠，阅读位置、缩放与助教对话保留，输入区可用。浮窗可能覆盖部分历史消息，可拖开、停靠或最小化。 | `ks-initial.png`、`ks-note1.png`、`ks-reading.png` |
| AT-02 | passed | 目录与检索同开，WebView 模拟 1280×800、设备像素比 1.5，标题栏、收起与停靠可用。Windows 全局缩放切换为 `not-tested`。 | `ks-small1.png` |
| AT-03 | passed | 拖动、缩放、停靠、恢复、深浅主题和重启后布局可用，记录停靠比例 0.45。光标与窗口边界另有组件测试。 | `ks-docked.png`、`ks-dark.png` |
| AT-04 | passed | 中文、列表、代码和行内及块公式预览，自动化覆盖输入法合成回车与快捷键。系统拼音候选窗实测为 `not-tested`。 | `ks-reading.png` |
| AT-05 | passed | 两份资料独立写入，切换和重启后分别读回。自动化覆盖未决写入和过期回调。 | `ks-slides-restart.png` |
| AT-06 | passed | 自动化固定插入时第 16 页并跳回。实机打开横向 PDF 第 3 页，点引用到第 4 页，滚至第 5 页，往返调整窗口和适宽缩放 4 次，阅读器、助教和笔记仍为第 5 页。 | `ks-reading.png`、`ks-line.png` |
| AT-07 | passed | PDF 跨页倒选用第 15–16 页自动化测试，实机验证同页选段、连续滚动和 PPT 页码、备注。PPT 为单张显示，跨张原生选区为 `not-tested`。 | `ks-slides.png` |
| AT-08 | passed | 摘入历史助教回答中的选段，记录会话和消息标识，不绑定教材页，无新模型请求。撤回后仍保留原文并标出“原回答已移除”。 | `ks-recall-local.png`、`ks-recall.png` |
| AT-09 | passed | 在 PDF 第 4 页与 PPT 第 2 张截取局部，生成两张 PNG，重新启动后图片和原页引用可读。原始 PPTX 到页面图的转换流程为 `not-tested`。 | `ks-reading.png`、`ks-slides-restart.png` |
| AT-10 | passed | 持有 SQLite 写锁超过 5 秒，界面显示未保存并保留本地草稿。释放后点重试，版本从 9 到 10。另在输入后 500 毫秒内正常关闭，重启读回最后一句。 | `ks-locked.png` |
| AT-11 | passed | 两个独立进程同时打开版本 8。甲写入版本 9，乙收到冲突提示，载入甲的内容后仍能查看乙的原草稿。 | `ks-two-windows.png`、`ks-conflict.png` |
| AT-12 | passed | 在测试副本标记资料已删除，笔记和图片仍可读，失效跳转禁用。Rust 测试另覆盖硬删除、来源哈希变化、页数从 16 缩至 15。完整重新导入流程为 `not-tested`。 | `ks-removed.png` |
| AT-13 | passed | 用“虚地”搜索、打开、跳回第 4 页。通过 Windows 另存为导出 `lecture-qa-export.zip`，校验 ZIP 完整性、`note.md`、可读来源标签、相对路径和 PNG 文件头。 | `ks-notes-search.png` |
| AT-14 | passed | 在无模型的独立工作区完成编辑、保存、查找、跳转和导出。系统级断网为 `not-tested`。 | `ks-notes-search.png` |
| AT-15 | passed | v17 副本自动升至 v18。完整性检查通过，无外键错误，资料文件哈希与旧库一致，旧书签保留。Rust 测试另核对题卡、高亮、研究历史及助教记录。 | `ks-initial.png` |
| AT-16 | passed | 将有正文、引用和实际 PNG 的加密 `.ksbackup` v1 与 v2 分别恢复到空工作区，校验正文及图片字节。远端 v1 使用模拟 S3。真实云端、旧客户端回退为 `not-tested`。 | 见上述 Rust 命令 |
| AT-17 | passed | 测试覆盖脚本、未知协议、远程图片、其他笔记的附件、超大 PNG、路径遍历、异常坐标、导出目标与失败回滚。 | 见上述 Vitest 与 Rust 命令 |
| AT-18 | passed | 本机服务每约 45 毫秒输出一个片段，共 200 个。桌面端同时从第 3 页滚到第 8 页并连续输入 92 个字符。逐字读回一致，笔记版本从 10 到 13，流结束后仍为 13。自动输入指令耗时 P95 为 4 毫秒，最大 5 毫秒。该数据仅反映指令返回时间，真人主观延迟和长时压力为 `not-tested`。 | `ks-stream.png`、`ks-stream-done.png` |
| AT-19 | passed | Windows 调试构建冷启动、正常关闭、重启后读回 PDF、PPT、助教历史、笔记、图片及引用。NSIS 安装和覆盖升级、发布构建、macOS 和 Linux 运行均为 `not-tested`。 | `ks-slides-restart.png`、`ks-reading.png` |

### 助教与批注补充验收

- `passed` 在副本撤回已保存的问题和回答，确认后输入区回填“什么是虚地？”，关闭并重新打开助教仍在。参见 `ks-recall-confirm.png` 和 `ks-recall-local.png`。
- `passed` 在第 3 页发问，阅读至第 8 页后重新生成、停止、编辑重发、再停止和重试。历史问题保留第 3 页，当前助教页码跟随至第 8 页。另一次请求模拟 HTTP 404，点重试后回答完成，同一个问题仅出现一次。参见 `ks-stop-edit.png`、`ks-error.png` 和 `ks-error-retried.png`。
- `passed` 自选 `#8253ee`，带抖动的笔画采样 28 次后停留 540 毫秒，渲染为一条直线，重启后可读。参见 `ks-line.png`。
- `not-tested` 真实 ChatGPT 登录、第三方在线模型及真实账号配额。本次覆盖失败后的本地交互，无法据此判断登录服务是否恢复。

### 便签直接编辑补充验收

- 在上述初次验收基础上，修改前端编辑器并复用原有存储。`pnpm test` 重新通过桌面端 71 个文件 505 项、交互模板 4 个文件 45 项。前端集成 7 个文件 159 项通过。另通过 `pnpm typecheck`、`pnpm lint`、`pnpm ipc:check`（149 项）及 `git diff --check`。
- 新用例覆盖直接改写已保存的段落、只展开一条公式、切换任务勾选、续写列表、保留本地截图、整条撤销页码、删除粗体边界的文字、粘贴网址替换选区，以及连续编辑后大小写两种 Shift+Z 事件的重做行为。
- 隔离 Windows WebView2 工作区中，将中文插入原有列表，等待“已保存”后正常关闭，重新启动内嵌前端的桌面程序，读取相同的文字、公式、PNG 和页码。随后在原位置选中并删除测试文字，核对 Markdown 与编辑前完全一致。中文输入用合成事件验证，未使用真人拼音候选窗或用户资料库。
- 在无头 Edge 中加载实际的 `ReaderQuickNotes`，用内存模拟笔记读写。在 300 和 400 像素宽的便签上检查深浅主题、选区和工具栏。确认可原地修改标题、列表、公式和助教摘录，预览返回后光标位置保留。连续两次编辑后可用 `Ctrl+Shift+Z` 和 `Ctrl+Y` 重做，重做栈为空时不会意外撤销。
- `pnpm --dir apps/desktop tauri build --debug --bundles nsis` 成功生成 Windows x64 调试安装包 `KnowStar_0.8.1_x64-setup.exe`（56.28 MiB）。以上桌面实测使用程序本体，未安装或覆盖现有版本。
