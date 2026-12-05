import { copyFileSync, existsSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(__dirname, "..");
const distDir = resolve(pkgRoot, "dist");
const stageDir = resolve(pkgRoot, "../../apps/desktop/src-tauri/assets/interactive-templates");

const TEMPLATE_SLUGS = [
  "flashcards",
  "quiz",
  "concept-map",
  "timeline",
  "step-derivation",
  "param-explorer",
  "comparison-table",
  "mindmap",
];

mkdirSync(stageDir, { recursive: true });
for (const slug of TEMPLATE_SLUGS) {
  const src = resolve(distDir, `${slug}.html`);
  if (!existsSync(src)) {
    throw new Error(`Missing built bundle: ${src}. Run build first.`);
  }
  const dst = resolve(stageDir, `${slug}.html`);
  copyFileSync(src, dst);
  console.log(`[interactive-templates] Staged ${slug}.html -> ${dst}`);
}
