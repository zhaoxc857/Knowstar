import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, unlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

test("lint skips the transient build directory but still checks desktop source", async () => {
  const { ESLint } = await import("eslint");
  const lint = new ESLint();
  assert.equal(await lint.isPathIgnored("src/main.tsx"), false);
  assert.equal(await lint.isPathIgnored(".dist-7DpZSf/assets/main.js"), true);
});

test("unchanged web assets do not force Tauri to relink, changed and missing files are rebuilt", t => {
  const cwd = mkdtempSync(join(tmpdir(), "knowstar-rebuild-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const compile = (...args) => execFileSync(process.execPath, [resolve("scripts/build.mjs"), ...args], {
    cwd, stdio: "pipe",
  });
  mkdirSync(join(cwd, "public"));
  const html = join(cwd, "index.html");
  const icon = join(cwd, "public", "icon.svg");
  const page = join(cwd, "dist", "index.html");
  const published = join(cwd, "dist", "icon.svg");
  writeFileSync(html, "<title>First</title>");
  writeFileSync(icon, "<svg/>");
  compile();
  for (const path of [page, published]) utimesSync(path, 1_700_000_000, 1_700_000_000);
  compile();
  for (const path of [page, published]) assert.equal(statSync(path).mtimeMs, 1_700_000_000_000);

  writeFileSync(html, "<title>Other</title>");
  unlinkSync(published);
  compile();
  assert.match(readFileSync(page, "utf8"), /Other/);
  assert.equal(readFileSync(published, "utf8"), "<svg/>");
  unlinkSync(icon);
  compile();
  assert.throws(() => statSync(published), { code: "ENOENT" });

  writeFileSync(html, '<script type="module" src="./missing.js"></script>');
  assert.throws(() => compile());
  assert.match(readFileSync(page, "utf8"), /Other/);
  assert.deepEqual(readdirSync(cwd).filter(name => name.startsWith(".dist-")), []);

  writeFileSync(html, "<title>%MODE%</title>");
  compile("--mode", "staging", "--outDir", "custom");
  assert.match(readFileSync(join(cwd, "custom", "index.html"), "utf8"), /staging/);
  assert.match(readFileSync(page, "utf8"), /Other/);
});
