
<h1 align="center">
  <img src="docs/brand/assets/knowstar-zh.webp" width="100%" alt="智星 KnowStar · 读懂这一页，试试下一题。">
</h1>

<p align="center">
  <strong>智星是一款本地优先的 AI 学习桌面应用。</strong><br>
  选中课件里的段落提问，点开引用回到原页。
</p>

<p align="center">
  <a href="https://github.com/zhaoxc857/Knowstar/releases/latest"><strong>下载桌面版</strong></a>&ensp;·&ensp;<a href="docs/examples/conditional-probability-zh.pdf">示例课件</a>&ensp;·&ensp;<a href="docs/learning-tools.md">使用指南</a>&ensp;·&ensp;<a href="README.en.md">English</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/assets/reader-zh-dark.png">
  <img src="docs/brand/assets/reader-zh.png" width="100%" alt="智星阅读器左侧显示条件概率课件，右侧助教用两个社团的人数解释分母的变化，并引用第 1 页。">
</picture>

<p align="center"><sub>阅读器与上下文 AI 助教　·　示例对话，实际回答取决于所选模型</sub></p>

## 换个条件，你会怎么解？

在[示例课件](docs/examples/conditional-probability-zh.pdf)里，全班 100 人，40 人参加摄影社，30 人参加跑团，12 人两者都参加。从跑团里抽人，分母是 30。换成从摄影社里抽，分母就变成了 40。

**在没有加入跑团的同学中随机选一人，这名同学参加摄影社的概率是多少？**

<details>
<summary><code>/hint</code>　只看第一步</summary>

先把代表跑团的整个圆盖住，包括两个圆的交集。剩下的同学里，哪些人还在摄影社的圆内？

</details>

<details>
<summary><code>/check</code>　核对分母和答案</summary>

没参加跑团的有 100 − 30 = 70 人。其中只参加摄影社的有 40 − 12 = 28 人。随机抽取的范围是这 70 人，所以概率为 **28 ÷ 70 = 40%**。

可以对照[示例课件第 2 页](docs/examples/conditional-probability-zh.pdf#page=2)的解法。想再试一次，在助教里输入 `/quiz 换一个场景，考考我怎么选分母`。

</details>

## 从一页课件到整门课

**把图带到下一页**<br>
点「钉图」框选课件中的图表，翻页时它会留在手边。用「添加遮挡」盖住答案，算完后点开核对，或直接生成图卡。点「本页关联」还能找回这页的[随手记](docs/quick-notes.md)和闪卡。

**按考试范围整理讲义**<br>
在「学习中心 → 复习文档」选择文件、章节或页码，选好讲义风格，核对用量后开始生成。遇到拿不准的公式，点引用跳回课件。做错的题可以在「错题集」里生成变式，检验自己能否独立做出来。

**用 15 分钟做一轮复习**<br>
在「复习 → FSRS 闪卡」选 15 分钟，智星会按预计用时安排到期卡、错题和已有变式，并解释推荐顺序。只有给闪卡自评后，才会更新下次复习时间。想安排接下来几天，可以把每天的空闲时间告诉[工作区 Agent](docs/workspace-agent/README.md)。

<details>
<summary><strong>试用 Agent、学习教练和技能</strong></summary>

- 在「AI 助手」中选定课程，切换到 Agent，保留「本地规则」。输入「从明天开始安排三天，每天最多两小时」，再补充「第二天少半小时」。重新预览每天的任务，确认后再应用。
- Agent 也能逐段改写笔记、创建练习和闪卡。改写笔记时可以逐项对照原文，只应用勾选的修改。
- 在阅读侧栏输入 `/`，可以选择苏格拉底式引导、费曼讲解或错因诊断。详见[助教指令与学习教练](docs/tutor-iteration.md)。
- 在 **Skills 管理器** 中浏览内置技能和可选社区技能。内置技能由 `skill.yaml` 和提示词模板定义，社区技能的用法见各自的 `SKILL.md`。

</details>

<details>
<summary><strong>查看学习记录，导出讲义和闪卡</strong></summary>

- 在[个人主页「我的」](docs/personal-profile.md)查看各门课的学习热力图、补记时间、关闭自动记录或导出成长报告。
- 单独导出当前讲义时，点「全屏查看 → 导出」。支持 PDF、Word、Markdown 和离线 HTML。
- Anki 导出支持文字卡（APKG、CSV）。图卡留在智星里复习。

</details>

## 安装与首次使用

[下载 KnowStar](https://github.com/zhaoxc857/Knowstar/releases/latest)　支持 Windows x64、macOS（Apple Silicon / Intel）和 Debian / Ubuntu x64。

**轻量版首次导入前**，请在新手引导或「设置 → 通用」里下载 bge-m3（约 580 MB）。它负责资料索引和检索。问答模型可以选「暂时跳过」，阅读、批注、遮挡制卡和限时复习都能在本机完成。

**从旧版升级到 v0.9 前**，请先[导出加密快照并保存密码](docs/releases/v0.9.0.md)。请勿用旧版打开升级后的数据库。

<details>
<summary><strong>如何选安装包和备份旧数据？</strong></summary>

| 系统 | 在发布页选择 |
| --- | --- |
| Windows x64 | 以 `-setup.exe` 结尾的安装程序 |
| macOS | Apple Silicon 选 `aarch64`，Intel 选 `x64`，扩展名为 `.dmg` |
| Debian / Ubuntu x64 | 含 `amd64` 的 `.deb` |

可用发布页的 `SHA256SUMS.txt` 核对文件。轻量版可按需下载导出工具 Pandoc 和 Typst。若提供完整版（文件名含 `-full`），这两项工具和 bge-m3 均已预装。

升级前，在旧版的「设置 → 备份与同步」中点「导出加密快照」，保存好文件和密码后退出。v0.9 首次启动会将支持的旧数据库原地升级到 v26。旧版科研项目不再显示，也不会自动迁移到其他应用。

</details>

<details>
<summary><strong>如何打开示例课件？</strong></summary>

1. 下载[两页条件概率课件](docs/examples/conditional-probability-zh.pdf)，拖入「学习中心 → 单文件资料」。也可以导入自己的 PDF、PPTX、DOCX、EPUB、Markdown 或 TXT 文件。
2. 解析完成后点「在阅读器中打开」。钉住第 1 页的两个圆，翻到第 2 页对照三种分母。
3. 关闭浮窗，重新钉住第 2 页的表格。遮住第一行的计算和概率，翻回第 1 页独立作答。点开遮挡核对，再点「生成闪卡」。

</details>

<details>
<summary><strong>如何接入 ChatGPT、DeepSeek 或本地模型？</strong></summary>

AI 问答和生成讲义需要另配主模型。在「设置 → 模型」中选择一种连接方式。

| 连接方式 | 设置 |
| --- | --- |
| ChatGPT 套餐 | 点「使用 ChatGPT 继续」，在浏览器授权，选中模型并点「设为主模型」。符合条件的请求会消耗套餐额度或点数。 |
| API | 点「添加服务商」，配置 DeepSeek 等服务商的 API Key，或接入 OpenAI 兼容接口。费用由服务商收取。 |
| 本地模型 | 先启动 Ollama 或 LM Studio 等本地服务，再添加「本地模型」并选择正在运行的模型。 |

在「角色分配」中核对主模型。回到阅读器，选中一段文字，点「问 AI 助手」即可提问。

</details>

## 资料与隐私

资料、索引、笔记和学习记录默认保存在本机。**使用云端模型时**，所选服务商可能收到问题、对话历史、相关摘录、页图或学习记录。发送前请核对模型、资料范围和费用估算。无法估价时仍可能收费。

生成复习文档时，「补识别」只发送勾选的页图，「整理目录」会使用所选文件中所有非隐藏页的标题和文字摘要。两项均可跳过。请对照原页核对 AI 给出的公式、图表解读和答案。

## 开发与贡献

[React 界面](apps/desktop/src) · [Tauri 与 Rust 核心](apps/desktop/src-tauri/src) · [Python 解析与向量计算](sidecar) · [学习教练](agents) · [技能](skills)

<details>
<summary><strong>从源码启动与测试</strong></summary>

建议使用与 [CI](.github/workflows/ci.yml) 一致的 Node.js 24、Rust 1.97.1 和 Python 3.12，另需 [pnpm 11.16.0](package.json)、uv 和对应平台的 Tauri 2 构建依赖。在仓库根目录安装依赖。

```sh
pnpm install --frozen-lockfile
uv sync --project sidecar --frozen
```

退出正在运行的智星，按终端选择下面一组命令，让开发版使用独立数据目录。

```powershell
# Windows PowerShell
$env:KNOWSTAR_DATA_DIR = Join-Path $HOME 'KnowStar-dev'
pnpm dev
```

```sh
# macOS / Linux
KNOWSTAR_DATA_DIR="$HOME/KnowStar-dev" pnpm dev
```

运行 `pnpm typecheck` 和 `pnpm test` 检查前端。修改桌面命令后运行 `pnpm ipc:sync` 和 `pnpm ipc:check`。其他测试和打包命令见[贡献指南](CONTRIBUTING.md)。

</details>

[贡献指南](CONTRIBUTING.md) · [教学质量评估](docs/learning-evaluation.md) · [发布流程](.github/workflows/release.yml)

---

<p align="center">
  <a href="LICENSE">AGPL-3.0-only</a>&ensp;·&ensp;<a href="LICENSE-THIRD-PARTY.md">第三方组件</a>&ensp;·&ensp;<a href="skills/community/THIRD_PARTY_NOTICES.md">社区技能授权与出处</a>
</p>
