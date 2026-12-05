import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import { viteSingleFile } from "vite-plugin-singlefile";

const __dirname = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const slug = process.env.TEMPLATE_SLUG || "flashcards";

function inlineKatexFontsPlugin(): Plugin {
  const katexCssPath = require.resolve("katex/dist/katex.min.css");
  const katexFontsDir = resolve(dirname(katexCssPath), "fonts");

  return {
    name: "knowstar-inline-katex-fonts",
    enforce: "pre",
    transform(code, id) {
      if (id.replace(/\\/g, "/").endsWith("katex/dist/katex.min.css")) {
        const transformed = code.replace(
          /src:url\(fonts\/([^)]+\.woff2)\) format\("woff2"\),url\(fonts\/[^)]+\.woff\) format\("woff"\),url\(fonts\/[^)]+\.ttf\) format\("truetype"\)/g,
          (_match, woff2File: string) => {
            const fontBytes = readFileSync(resolve(katexFontsDir, woff2File));
            const b64 = fontBytes.toString("base64");
            return `src:url("data:font/woff2;base64,${b64}") format("woff2")`;
          },
        );
        return { code: transformed, map: null };
      }
      return null;
    },
  };
}

function stripExternalDocUrlsPlugin(): Plugin {
  return {
    name: "knowstar-strip-external-doc-urls",
    enforce: "post",
    generateBundle(_options, bundle) {
      for (const chunk of Object.values(bundle)) {
        if (chunk.type === "asset" && typeof chunk.source === "string" && chunk.fileName.endsWith(".html")) {
          chunk.source = chunk.source.replaceAll("https://react.dev/errors/", "react-error://");
        }
        if (chunk.type === "chunk" && typeof chunk.code === "string") {
          chunk.code = chunk.code.replaceAll("https://react.dev/errors/", "react-error://");
        }
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), inlineKatexFontsPlugin(), viteSingleFile(), stripExternalDocUrlsPlugin()],
  build: {
    outDir: resolve(__dirname, "dist"),
    emptyOutDir: false,
    assetsInlineLimit: 1024 * 1024,
    cssCodeSplit: false,
    minify: true,
    rollupOptions: {
      input: resolve(__dirname, `templates/${slug}.html`),
      output: {
        entryFileNames: `${slug}.js`,
        assetFileNames: `${slug}.[ext]`,
      },
    },
  },
});
