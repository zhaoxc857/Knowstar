<div align="center">

# ⭐ KnowStar

**AI 驱动的全栈式学习桌面应用** · [English](./README.en.md)

导入课件、电子书，自动生成预习 / 正式学习 / 课后练习 / 错题集 / 复习全流程学习资料。

</div>

> [!WARNING]
> 项目处于早期开发阶段（M0 工程骨架），尚未发布可用版本。

## ✨ 特性（规划中）

- 📚 **多格式导入**：PDF / PPTX / DOCX / EPUB / Markdown，支持扫描件 OCR 与图像理解
- 🧭 **五阶段学习流**：预习 → 正式学习 → 课后练习 → 错题集 → 复习（FSRS 间隔重复）
- 🧩 **Skills 体系**：内置学习 Skills，支持自定义并兼容导入 `SKILL.md`
- 🤖 **多模型**：默认 DeepSeek，兼容任意 OpenAI 兼容接口（通义、智谱、Kimi、Ollama…）
- 📄 **多格式导出**：Markdown / PDF / DOCX / 交互式 HTML / 思维导图 / Anki
- 🔒 **本地优先**：数据存本地，API Key 存系统钥匙串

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
