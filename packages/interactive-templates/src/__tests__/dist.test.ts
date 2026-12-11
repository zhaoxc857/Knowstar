import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { inlineKatexFontsCss } from "../../vite.config";
import { TEMPLATE_SLUGS } from "../index";

const ALLOWED_XML_NAMESPACES = new Set([
  "http://www.w3.org/2000/svg",
  "http://www.w3.org/1998/Math/MathML",
  "http://www.w3.org/1999/xlink",
  "http://www.w3.org/XML/1998/namespace",
]);

function extractHttpUrls(html: string): string[] {
  const matches = html.match(/https?:\/\/[^\s"'`<>\\)]+/gi) ?? [];
  return matches.filter((u) => !ALLOWED_XML_NAMESPACES.has(u));
}

describe("Staged single-file HTML templates", () => {
  const stageDir = resolve(process.cwd(), "../../apps/desktop/src-tauri/assets/interactive-templates");
  const distDir = resolve(process.cwd(), "dist");

  it.each(TEMPLATE_SLUGS)("%s staged HTML exists, is self-contained, and has zero external URLs", (slug) => {
    const stagedPath = resolve(stageDir, `${slug}.html`);
    expect(existsSync(stagedPath)).toBe(true);

    const html = readFileSync(stagedPath, "utf8");
    expect(html).toContain('<script type="application/json" id="ks-data">{}</script>');
    expect(html).not.toMatch(/<script[^>]+src\s*=\s*["']https?:\/\//i);
    expect(html).not.toMatch(/<link[^>]+href\s*=\s*["']https?:\/\//i);
    expect(html).not.toMatch(/url\(\s*["']?fonts\//i);

    const externalUrls = extractHttpUrls(html);
    expect(externalUrls).toEqual([]);

    const distPath = resolve(distDir, `${slug}.html`);
    if (existsSync(distPath)) {
      expect(readFileSync(distPath, "utf8")).toBe(html);
    }
  });

  it("inlineKatexFontsCss embeds woff2 data URIs and asserts non-zero replacements when @font-face woff2 exists", () => {
    const req = createRequire(import.meta.url);
    const katexCssPath = req.resolve("katex/dist/katex.min.css");
    const fontsDir = resolve(dirname(katexCssPath), "fonts");
    const rawCss = readFileSync(katexCssPath, "utf8");

    const inlined = inlineKatexFontsCss(rawCss, fontsDir);
    expect(inlined).toContain("data:font/woff2;base64,");
    expect(inlined).not.toMatch(/url\(\s*["']?fonts\//i);

    expect(() =>
      inlineKatexFontsCss("@font-face{font-family:X;src:local('KaTeX_Main.woff2')}", fontsDir),
    ).toThrow(/replaced 0 rules/);
  });
});
