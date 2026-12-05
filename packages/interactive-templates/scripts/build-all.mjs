import { copyFileSync, mkdirSync, renameSync, existsSync, rmSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const __dirname = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(__dirname, "..");
const distDir = resolve(pkgRoot, "dist");
const templatesSubdir = resolve(distDir, "templates");

export const TEMPLATE_SLUGS = [
  "flashcards",
  "quiz",
  "concept-map",
  "timeline",
  "step-derivation",
  "param-explorer",
  "comparison-table",
  "mindmap",
];

function runBuildAll() {
  rmSync(distDir, { recursive: true, force: true });
  mkdirSync(distDir, { recursive: true });

  const viteBin = resolve(pkgRoot, "node_modules", "vite", "bin", "vite.js");

  for (const slug of TEMPLATE_SLUGS) {
    console.log(`[interactive-templates] Building ${slug}...`);
    execFileSync(process.execPath, [viteBin, "build"], {
      cwd: pkgRoot,
      env: { ...process.env, TEMPLATE_SLUG: slug },
      stdio: "inherit",
    });

    const nestedOut = resolve(templatesSubdir, `${slug}.html`);
    const flatOut = resolve(distDir, `${slug}.html`);
    if (existsSync(nestedOut)) {
      renameSync(nestedOut, flatOut);
    }
    if (!existsSync(flatOut)) {
      throw new Error(`Expected built template at ${flatOut}`);
    }
  }

  rmSync(templatesSubdir, { recursive: true, force: true });
  stageAll();
}

export function stageAll() {
  const stageDir = resolve(pkgRoot, "../../apps/desktop/src-tauri/assets/interactive-templates");
  mkdirSync(stageDir, { recursive: true });
  for (const slug of TEMPLATE_SLUGS) {
    const src = resolve(distDir, `${slug}.html`);
    const dst = resolve(stageDir, `${slug}.html`);
    copyFileSync(src, dst);
    console.log(`[interactive-templates] Staged ${slug}.html -> ${dst}`);
  }
}

runBuildAll();
