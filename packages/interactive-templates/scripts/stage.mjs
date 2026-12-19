import { copyFileSync, existsSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(__dirname, "..");
const distDir = resolve(pkgRoot, "dist");
const stageDir = resolve(pkgRoot, "../../apps/desktop/src-tauri/assets/interactive-templates");

const ASSETS = [
  "runtime.js",
  "runtime.css",
  "flashcards.html",
  "quiz.html",
  "concept-map.html",
  "timeline.html",
  "step-derivation.html",
  "param-explorer.html",
  "comparison-table.html",
  "mindmap.html",
];

mkdirSync(stageDir, { recursive: true });
for (const file of ASSETS) {
  const src = resolve(distDir, file);
  if (!existsSync(src)) {
    throw new Error(`Missing built asset: ${src}. Run build first.`);
  }
  const dst = resolve(stageDir, file);
  copyFileSync(src, dst);
  console.log(`[interactive-templates] Staged ${file} -> ${dst}`);
}
