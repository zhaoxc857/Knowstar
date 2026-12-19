import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const __dirname = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(__dirname, "..");
const distDir = resolve(pkgRoot, "dist");

export const TEMPLATE_SPECS = [
  { slug: "flashcards", title: "KnowStar 交互式闪卡" },
  { slug: "quiz", title: "KnowStar 交互式测验" },
  { slug: "concept-map", title: "KnowStar 概念图谱" },
  { slug: "timeline", title: "KnowStar 演进时间线" },
  { slug: "step-derivation", title: "KnowStar 分步推导" },
  { slug: "param-explorer", title: "KnowStar 参数探索" },
  { slug: "comparison-table", title: "KnowStar 对比矩阵" },
  { slug: "mindmap", title: "KnowStar 思维导图" },
];

export const TEMPLATE_SLUGS = TEMPLATE_SPECS.map((t) => t.slug);
export const RUNTIME_ASSETS = ["runtime.js", "runtime.css"];

function renderTemplateShell(slug, title) {
  return [
    "<!doctype html>",
    `<html lang="zh-CN" data-ks-template="${slug}">`,
    "  <head>",
    '    <meta charset="UTF-8" />',
    '    <meta name="viewport" content="width=device-width, initial-scale=1.0" />',
    `    <title>${title}</title>`,
    '    <link rel="stylesheet" href="ks-lib://interactive-runtime" />',
    "  </head>",
    "  <body>",
    `    <div id="root" data-ks-template="${slug}"></div>`,
    '    <script type="application/json" id="ks-data">{}</script>',
    '    <script src="ks-lib://interactive-runtime"></script>',
    "  </body>",
    "</html>",
    "",
  ].join("\n");
}

function runBuildAll() {
  rmSync(distDir, { recursive: true, force: true });
  mkdirSync(distDir, { recursive: true });

  const viteBin = resolve(pkgRoot, "node_modules", "vite", "bin", "vite.js");
  console.log("[interactive-templates] Building unified runtime bundle (runtime.js + runtime.css)...");
  execFileSync(process.execPath, [viteBin, "build"], {
    cwd: pkgRoot,
    env: { ...process.env },
    stdio: "inherit",
  });

  for (const asset of RUNTIME_ASSETS) {
    const outPath = resolve(distDir, asset);
    if (!existsSync(outPath)) {
      throw new Error(`Expected built unified runtime asset at ${outPath}`);
    }
  }

  for (const { slug, title } of TEMPLATE_SPECS) {
    const outPath = resolve(distDir, `${slug}.html`);
    writeFileSync(outPath, renderTemplateShell(slug, title), "utf8");
  }

  stageAll();
}

export function stageAll() {
  const stageDir = resolve(pkgRoot, "../../apps/desktop/src-tauri/assets/interactive-templates");
  mkdirSync(stageDir, { recursive: true });
  for (const asset of RUNTIME_ASSETS) {
    const src = resolve(distDir, asset);
    const dst = resolve(stageDir, asset);
    copyFileSync(src, dst);
    console.log(`[interactive-templates] Staged ${asset} -> ${dst}`);
  }
  for (const slug of TEMPLATE_SLUGS) {
    const src = resolve(distDir, `${slug}.html`);
    const dst = resolve(stageDir, `${slug}.html`);
    copyFileSync(src, dst);
    console.log(`[interactive-templates] Staged ${slug}.html -> ${dst}`);
  }
}

runBuildAll();
