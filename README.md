![智星 KnowStar](docs/brand/assets/knowstar-banner.svg)

# 智星 KnowStar

[English](README.en.md) · [下载安装包](https://github.com/zhaoxc857/Knowstar/releases/latest) · [教学质量评估](docs/learning-evaluation.md) · [参与开发](CONTRIBUTING.md)

智星是一款本地优先的 AI 学习桌面应用。你可以围绕整门课程制定计划，也可以只选一份课件，针对一章内容预习、练习和复习。

## 用一份课件开始

1. **导入资料**。添加 PDF、PPTX 或笔记。可先建课程，也可以单独打开一份文件。阅读时可划词、批注，并从引用返回原文。
2. **预习与精读**。先做诊断题，找出需要补齐的先修知识。结合原文生成讲义，向助教追问不理解的地方。
3. **练习与纠错**。用所学内容做题。把做错的题归入错题集，练习对应变式，再尝试迁移题。
4. **间隔复习**。查看到期卡片和薄弱知识点。复习记录会影响之后的学习建议。

**上下文 AI 助教**可以结合你正在阅读的资料答疑。三位学习助教分别负责引导提问、费曼讲解和诊断误解。

打开 **Skills 管理器**，可以查看 14 项内置学习技能和 9 项可选社区技能。每项技能的用途和使用说明见对应目录的 `SKILL.md`。学习成果可导出为 Markdown、PDF 或 Word 文档，复习卡片可导出到 Anki。

## 安装与升级

在 [最新版发布页](https://github.com/zhaoxc857/Knowstar/releases/latest) 下载对应系统的文件。可使用同一页的 `SHA256SUMS.txt` 检查下载是否完整。

| 系统 | 安装包 |
| --- | --- |
| Windows x64 | `-setup.exe` |
| macOS Apple Silicon | `aarch64.dmg` |
| macOS Intel | `x64.dmg` |
| Debian / Ubuntu x64 | `amd64.deb` |

轻量版会在需要时下载 bge-m3 向量模型及 Pandoc、Typst 导出工具。首次使用这些功能需要联网。

**从 v0.7 或更早版本升级**。请先在旧版完成本地备份。v0.8 沿用智星的数据目录，保留课程、资料、学习记录和旧数据库结构。旧版科研项目不再显示，历史数据不会自动转移到其他应用。请保留完整备份，避免让两款应用同时读写同一目录。

## 数据与模型

资料、向量索引和学习进度保存在本机。启用云端模型时，请求可能包含提问、相关资料片段和对话内容。可在设置中选择模型提供方，使用前请确认其数据处理方式与费用。生成的讲解与判分可能有误，请结合原文核对。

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
