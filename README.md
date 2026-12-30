![智星 KnowStar](docs/brand/assets/knowstar-banner.svg)

# 智星 KnowStar

[English](README.en.md) · [下载安装包](https://github.com/zhaoxc857/Knowstar/releases/latest) · [教学质量评估](docs/learning-evaluation.md) · [参与开发](CONTRIBUTING.md)

智星是一款本地优先的 AI 学习桌面应用。你可以围绕整门课程制定计划，也可以只选一份课件，针对一章内容预习、练习和复习。

## 用一份课件开始

1. **导入资料**。添加 PDF、PPTX 或笔记，解析后可直接选择提炼、生成、学习或练习。可先建课程，也可以单独打开一份文件。阅读时可划词、批注，并从引用返回原文。
2. **预习与精读**。先做诊断题，找出需要补齐的先修知识。结合原文生成讲义，向助教追问不理解的地方。
3. **练习与纠错**。用所学内容做题。把做错的题归入错题集，练习对应变式，再尝试迁移题。
4. **间隔复习**。查看到期卡片和薄弱知识点。复习记录会影响之后的学习建议。

**上下文 AI 助教**可以结合你正在阅读的资料答疑。三位学习助教分别负责引导提问、费曼讲解和诊断误解。

在阅读侧栏或独立对话输入 `/` 查看指令。用 `/quiz` 自测，或用 `/hint` 获取下一步提示。生成中按 Enter 可将追问排队，按 Esc 可停止。详见[学习助手使用指南](docs/tutor-iteration.md)。

**[工作区 Agent](docs/workspace-agent/README.md)** 可以按每天的空闲时间起草复习计划，也能分段改写笔记、创建练习和闪卡。你可以接着补充条件，核对修改预览后再应用。

打开 **Skills 管理器**，可以查看 14 项内置学习技能和 5 项可选社区技能。每项技能的用途和使用说明见对应目录的 `SKILL.md`。学习成果可导出为 Markdown、PDF 或 Word 文档，复习卡片可导出到 Anki。

## 安装与升级

在 [最新版发布页](https://github.com/zhaoxc857/Knowstar/releases/latest) 下载对应系统的文件。可使用同一页的 `SHA256SUMS.txt` 检查下载是否完整。

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `-setup.exe` |
| macOS Apple Silicon | `aarch64.dmg` |
| macOS Intel | `x64.dmg` |
| Debian / Ubuntu x64 | `amd64.deb` |

[v0.9.0 更新说明](docs/releases/v0.9.0.md)

轻量版会在需要时下载 bge-m3 向量模型及 Pandoc、Typst 导出工具。首次使用这些功能需要联网。

**升级到 v0.9 前**，请先用原版本完成加密备份，记好密码并退出旧程序。新版沿用智星的数据目录，首次打开时会将支持的旧数据库升级至 v26。不要用旧版打开升级后的数据库。旧版科研项目不再显示，历史数据不会自动转移到其他应用。请保留完整备份，避免让两款应用同时读写同一目录。

## 数据与模型

资料、向量索引和学习进度保存在本机。启用云端模型时，请求可能包含提问、相关资料片段和对话内容。可在设置中选择模型提供方，使用前请确认其数据处理方式与费用。生成的讲解与判分可能有误，请结合原文核对。

## 个人主页与学习档案

点击侧栏底部的「我的」，可编辑本地资料、按课程查看学习热力图、补记时间或导出成长报告。自动记录可在主页设置中关闭。学习日按去重时长满 5 分钟或至少 1 次有效活动计算。详见[个人主页与学习档案使用说明](docs/personal-profile.md)。

## 本地开发

准备 Node.js 22 或更新版本、项目指定版本的 pnpm、Rust stable、Python 3.12、uv 和对应平台的 Tauri 2 构建依赖。

```sh
pnpm install --frozen-lockfile
uv sync --project sidecar --frozen
pnpm dev
```

- `apps/desktop/src` 包含 React 界面、阅读器、助教和学习流程。
- `apps/desktop/src-tauri` 包含命令、SQLite 迁移、检索、学习记录和导出。
- `sidecar` 处理资料解析、OCR 及本地向量计算。
- `agents` 和 `skills` 包含学习助教与技能配置。

修改桌面接口后运行 `pnpm ipc:sync` 和 `pnpm ipc:check`。测试命令见[贡献指南](CONTRIBUTING.md)，发布工作流见 [release.yml](.github/workflows/release.yml)。

## 许可

[AGPL-3.0-only](LICENSE) · [第三方组件](LICENSE-THIRD-PARTY.md) · [社区技能授权与出处](skills/community/THIRD_PARTY_NOTICES.md)
