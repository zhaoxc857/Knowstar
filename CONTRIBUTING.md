# Contributing to KnowStar / 贡献指南

## Repository layout / 仓库结构

```text
agents/                         3 learning agent manifests (agent.yaml + zh-CN/en-US prompts)
apps/desktop/                   React 19 + TS frontend
apps/desktop/src-tauri/         Rust core (Tauri 2, SQLite schema v19)
packages/interactive-templates/ Sandboxed KP-scoped interactive micro-widget templates
scripts/                        Export binary fetcher (fetch-export-bins.py) & desktop icon pipeline (generate_icons.py)
sidecar/                        Python 3.12 worker for PDF parsing and bge-m3 embeddings over JSON-RPC
skills/builtin/                 14 built-in learning skills (YAML + Jinja2 prompt templates)
skills/community/               5 curated opt-in community SKILL.md packs (see skills/community/THIRD_PARTY_NOTICES.md)
skills/_shared/                 Shared detail-tier and KnowStar Doc formatting partials
tests/e2e/                      Cross-stack contract tests, offline frontend E2E, Rust E2E, and Sidecar E2E suites
```

The desktop app lists **19 skills** (14 built-in and 5 community).

## Setup / 环境

```bash
pnpm install --frozen-lockfile
uv sync --project sidecar --frozen
pnpm dev            # starts Vite + Tauri; sidecar runs via `uv run` in dev
```

## Local builds / 本地构建

Run these commands at the repository root. The Full build downloads any missing model files and export tools.

| Command | 产物 |
| --- | --- |
| `pnpm --dir apps/desktop build` | 仅构建前端，输出到 `apps/desktop/dist` |
| `pnpm build:lite --no-bundle` | 编译桌面程序，跳过安装包压缩 |
| `pnpm build:lite` | 轻量安装包，模型和导出工具按需下载 |
| `pnpm build:full` | 完整安装包，包含 bge-m3、Pandoc 和 Typst |
| `pnpm build:windows` | 只编译一次桌面程序，在 `dist/` 的独立目录中生成轻量版、完整版和 `SHA256SUMS.txt` |
| `pnpm build` | 使用本机已有的导出工具文件打包，跳过模型下载和打包 |

单独运行 `build:lite` 或 `build:full` 会写入 `target/release/bundle/nsis/` 下的同名文件。需要同时保留两版时，使用 `pnpm build:windows`。

本地构建每次都会检查 TypeScript 并运行 Vite。只有前端输出完全相同时才保留原有文件时间，避免触发 Rust 重新链接。Python 组件使用 `build.py --reuse`，会核对源码、依赖版本和打包文件的 SHA-256。完整版从 `sidecar/models/bge-m3` 单独加入模型文件，轻量版不会把本机模型一起打包。

CI and release jobs omit `--reuse` for a clean Python bundle. To force a clean local freeze, run `uv --directory sidecar run --frozen python build.py`.

## Checks / 检查

```bash
pnpm ipc:check
pnpm lint && pnpm typecheck && pnpm test
pnpm --dir apps/desktop test:bundle
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
cd sidecar && uv run pytest && cd ..
uv run --with pytest pytest -c tests/e2e/pytest.ini tests/e2e/contracts -v
uv run --with pillow python scripts/generate_icons.py --verify
```

After changing a Rust command signature or an input type, run `pnpm ipc:sync`
and review the generated registry. Use `invokeCommand` from `@/lib/ipc` in
command wrappers. `pnpm ipc:check` checks registry freshness, the wrappers and
the compile-only cases in `src/lib/ipc.typecheck.ts`.

修改 Rust 命令或输入结构后，运行 `pnpm ipc:sync` 并检查生成结果。
前端命令统一通过 `@/lib/ipc` 的 `invokeCommand` 调用。

## Conventions / 约定

- Commits follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:` …).
- Every user-facing string goes through i18n; add keys to **both** `zh-CN` and `en-US` (CI checks parity).
- Rust returns error *codes*; the frontend translates them.
- New dependencies must be AGPL-3.0 compatible; third-party notices live in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md) and [skills/community/THIRD_PARTY_NOTICES.md](skills/community/THIRD_PARTY_NOTICES.md).

## License

By contributing you agree that your contributions are licensed under AGPL-3.0.
