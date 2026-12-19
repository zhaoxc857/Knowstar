import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const __dirname = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

export function inlineKatexFontsCss(code: string, katexFontsDir: string): string {
  const hasWoff2FontFace = /@font-face[\s\S]*?\.woff2/i.test(code);
  let replacedCount = 0;
  const transformed = code.replace(
    /src:\s*url\(["']?(?:(?:\.\/)?fonts\/)?([^"')/]+\.woff2)["']?\)\s*format\(["']woff2["']\)(?:\s*,\s*url\([^)]+\.woff["']?\)\s*format\(["']woff["']\))?(?:\s*,\s*url\([^)]+\.ttf["']?\)\s*format\(["']truetype["']\))?/g,
    (_match, woff2File: string) => {
      const fontBytes = readFileSync(resolve(katexFontsDir, woff2File));
      const b64 = fontBytes.toString("base64");
      replacedCount += 1;
      return `src:url("data:font/woff2;base64,${b64}") format("woff2")`;
    },
  );
  if (hasWoff2FontFace && replacedCount === 0) {
    throw new Error(
      "knowstar-inline-katex-fonts: matched @font-face .woff2 reference in KaTeX CSS but replaced 0 rules",
    );
  }
  return transformed;
}

function inlineKatexFontsPlugin(): Plugin {
  const katexCssPath = require.resolve("katex/dist/katex.min.css");
  const katexFontsDir = resolve(dirname(katexCssPath), "fonts");

  return {
    name: "knowstar-inline-katex-fonts",
    enforce: "pre",
    load(id) {
      const cleanId = id.split("?")[0].replace(/\\/g, "/");
      if (cleanId.endsWith("katex/dist/katex.min.css")) {
        const rawCss = readFileSync(katexCssPath, "utf8");
        return inlineKatexFontsCss(rawCss, katexFontsDir);
      }
      return null;
    },
    transform(code, id) {
      const cleanId = id.split("?")[0].replace(/\\/g, "/");
      if (cleanId.endsWith("katex/dist/katex.min.css") && !code.includes("data:font/woff2;base64,")) {
        return { code: inlineKatexFontsCss(code, katexFontsDir), map: null };
      }
      return null;
    },
  };
}

function sanitizeInlineBundlePlugin(): Plugin {
  return {
    name: "knowstar-sanitize-inline-bundle",
    enforce: "post",
    generateBundle(_options, bundle) {
      for (const chunk of Object.values(bundle)) {
        if (chunk.type === "asset" && typeof chunk.source === "string") {
          let src = chunk.source.replaceAll("https://react.dev/errors/", "react-error://");
          if (chunk.fileName.endsWith(".css")) {
            src = src.replace(/<\/style/gi, "<\\/style");
          }
          chunk.source = src;
        }
        if (chunk.type === "chunk" && typeof chunk.code === "string") {
          chunk.code = chunk.code
            .replaceAll("https://react.dev/errors/", "react-error://")
            .replace(/<\/script/gi, "<\\/script");
        }
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), inlineKatexFontsPlugin(), sanitizeInlineBundlePlugin()],
  define: {
    "process.env.NODE_ENV": JSON.stringify("production"),
  },
  build: {
    outDir: resolve(__dirname, "dist"),
    emptyOutDir: false,
    assetsInlineLimit: 1024 * 1024,
    cssCodeSplit: false,
    chunkSizeWarningLimit: 1024,
    minify: true,
    rollupOptions: {
      input: resolve(__dirname, "src/runtime.tsx"),
      output: {
        format: "iife",
        name: "KnowStarInteractiveRuntime",
        entryFileNames: "runtime.js",
        assetFileNames: (assetInfo) => {
          const names = assetInfo.names ?? [];
          if (names.some((n) => n.endsWith(".css")) || assetInfo.name?.endsWith(".css")) {
            return "runtime.css";
          }
          return "runtime.[ext]";
        },
      },
    },
  },
});
