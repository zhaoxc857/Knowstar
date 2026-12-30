import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";

// Explicit CLI options can select a different root, mode or output folder.
// Only manage dist for the default embedded frontend.
if (process.argv.length > 2) {
  const cli = fileURLToPath(new URL("bin/vite.js", import.meta.resolve("vite/package.json")));
  const result = spawnSync(process.execPath, [cli, "build", ...process.argv.slice(2)], { stdio: "inherit" });
  if (result.error) throw result.error;
  process.exit(result.status ?? 1);
}

// Tauri tracks every embedded file by mtime. Vite normally rewrites the full
// directory even for an unchanged build, triggering another native link.
function identical(left, right) {
  const entries = readdirSync(left, { withFileTypes: true });
  if (entries.length !== readdirSync(right).length) return false;
  return entries.every(entry => {
    const a = join(left, entry.name);
    const b = join(right, entry.name);
    const stat = lstatSync(b, { throwIfNoEntry: false });
    if (entry.isDirectory()) return stat?.isDirectory() && identical(a, b);
    return entry.isFile() && stat?.isFile() && readFileSync(a).equals(readFileSync(b));
  });
}

const dist = resolve("dist");
const next = mkdtempSync(resolve(".dist-"));
try {
  // Run Vite on every build, including public assets and plugin outputs.
  await build({ build: { outDir: next } });
  if (!existsSync(dist)) {
    renameSync(next, dist);
  } else if (!lstatSync(dist).isDirectory() || existsSync(join(dist, ".git"))) {
    throw new Error(`Refusing to replace a linked or non-build directory: ${dist}`);
  } else if (identical(next, dist)) {
    console.log("Frontend unchanged, keeping embedded asset timestamps.");
  } else {
    const previous = next + "-previous";
    renameSync(dist, previous);
    try {
      renameSync(next, dist);
    } catch (error) {
      renameSync(previous, dist);
      throw error;
    }
    rmSync(previous, { recursive: true, force: true, maxRetries: 3 });
  }
} finally {
  rmSync(next, { recursive: true, force: true, maxRetries: 3 });
}
