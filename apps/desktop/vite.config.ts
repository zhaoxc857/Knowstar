/// <reference types="vitest/config" />
import fs from "node:fs";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath, URL } from "node:url";

const host = process.env.TAURI_DEV_HOST;
const SLIM_MERMAID_PUBLIC_PATH = "/sandbox-libs/mermaid.js";
const SLIM_MERMAID_BUNDLE_FILE = "sandbox-libs/mermaid.js";
const SLIM_MERMAID_ASSET_PATH = fileURLToPath(
  new URL("./src-tauri/assets/sandbox-libs/mermaid.js", import.meta.url),
);
const SLIM_MERMAID_LOADER_PATH = fileURLToPath(
  new URL("./src/lib/mermaidSlimLoader.ts", import.meta.url),
);

function stripLegacyKatexFontsPlugin(): Plugin {
  return {
    name: "knowstar-strip-legacy-katex-fonts",
    enforce: "pre",
    transform(code, id) {
      const cleanId = id.split("?")[0].replace(/\\/g, "/");
      if (!cleanId.endsWith("katex/dist/katex.min.css")) return null;
      const transformed = code.replace(
        /,url\(["']?fonts\/[^"')]+?\.woff["']?\)\s*format\(["']woff["']\)|,url\(["']?fonts\/[^"')]+?\.ttf["']?\)\s*format\(["']truetype["']\)/g,
        "",
      );
      return { code: transformed, map: null };
    },
  };
}

/**
 * Eliminates the duplicate 4.90 MiB Vite Mermaid/ELK/Cytoscape chunk closure from `dist/assets/`.
 * - Serves `/sandbox-libs/mermaid.js` directly from `src-tauri/assets/sandbox-libs/mermaid.js` in dev.
 * - Emits `sandbox-libs/mermaid.js` as a single `'self'`-origin asset in `dist/` during production builds
 *   (zero CSP changes, and reused by Tauri Rust `asset_resolver()` so `knowstar.exe` embeds only 1 copy).
 */
function knowstarSlimMermaidPlugin(): Plugin {
  return {
    name: "knowstar-slim-mermaid",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const rawUrl = req.url ?? "";
        const pathname = rawUrl.split("?")[0];
        if (pathname !== SLIM_MERMAID_PUBLIC_PATH) {
          next();
          return;
        }
        if (req.method !== "GET" && req.method !== "HEAD") {
          next();
          return;
        }
        try {
          const stat = fs.statSync(SLIM_MERMAID_ASSET_PATH);
          res.statusCode = 200;
          res.setHeader("Content-Type", "application/javascript; charset=utf-8");
          res.setHeader("Content-Length", String(stat.size));
          res.setHeader("Cache-Control", "no-cache");
          if (req.method === "HEAD") {
            res.end();
            return;
          }
          fs.createReadStream(SLIM_MERMAID_ASSET_PATH).pipe(res);
        } catch {
          res.statusCode = 404;
          res.end("Missing sandbox-libs/mermaid.js; run `node scripts/build-slim-mermaid.mjs`.");
        }
      });
    },
    generateBundle() {
      if (!fs.existsSync(SLIM_MERMAID_ASSET_PATH)) {
        this.error(
          `Missing ${SLIM_MERMAID_ASSET_PATH}. Run 'node scripts/build-slim-mermaid.mjs' first.`,
        );
      }
      const source = fs.readFileSync(SLIM_MERMAID_ASSET_PATH);
      this.emitFile({
        type: "asset",
        fileName: SLIM_MERMAID_BUNDLE_FILE,
        source,
      });
    },
  };
}

// https://v2.tauri.app/start/frontend/vite/
export default defineConfig(({ mode }) => {
  const isVitest = Boolean(process.env.VITEST) || mode === "test";

  return {
    plugins: [react(), tailwindcss(), stripLegacyKatexFontsPlugin(), knowstarSlimMermaidPlugin()],
    resolve: {
      alias: {
        "@": fileURLToPath(new URL("./src", import.meta.url)),
        ...(isVitest ? {} : { mermaid: SLIM_MERMAID_LOADER_PATH }),
      },
    },
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
      host: host || false,
      hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
      watch: { ignored: ["**/src-tauri/**"] },
    },
    envPrefix: ["VITE_", "TAURI_ENV_*"],
    build: {
      target: ["chrome111", "edge111", "safari16.4"],
      minify: !process.env.TAURI_ENV_DEBUG,
      sourcemap: !!process.env.TAURI_ENV_DEBUG,
      rollupOptions: {
        output: {
          manualChunks(id) {
            if (!id.includes("node_modules")) return undefined;
            if (id.includes("pdfjs-dist")) return "pdfjs-vendor";
            if (id.includes("katex")) return "katex-vendor";
            if (
              id.includes("react-markdown") ||
              id.includes("remark-") ||
              id.includes("rehype-") ||
              id.includes("micromark") ||
              id.includes("mdast-") ||
              id.includes("hast-") ||
              id.includes("unified")
            ) {
              return "markdown-vendor";
            }
            return undefined;
          },
        },
      },
    },
    test: {
      environment: "jsdom",
      globals: true,
      setupFiles: ["./src/test/setup.ts"],
      include: ["src/**/*.test.{ts,tsx}"],
    },
  };
});
