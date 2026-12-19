import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const frontendDir = path.dirname(fileURLToPath(import.meta.url));
const e2eDir = path.resolve(frontendDir, "..");
const repoRoot = path.resolve(e2eDir, "../..");
const desktopRoot = path.resolve(repoRoot, "apps/desktop");
const desktopSrc = path.resolve(desktopRoot, "src");
const desktopModules = path.resolve(desktopRoot, "node_modules");

const desktopRequire = createRequire(path.join(desktopRoot, "package.json"));
const { defineConfig } = desktopRequire("vite");
const react = desktopRequire("@vitejs/plugin-react").default ?? desktopRequire("@vitejs/plugin-react");
const tailwindcss = desktopRequire("@tailwindcss/vite").default ?? desktopRequire("@tailwindcss/vite");

export function createE2EVitestConfig(
  relativeIncludes: string[],
  relativeExcludes: string[] = [],
) {
  return defineConfig({
    root: desktopRoot,
    plugins: [react(), tailwindcss()],
    resolve: {
      alias: [
        { find: "@", replacement: desktopSrc },
        { find: "react/jsx-runtime", replacement: path.join(desktopModules, "react/jsx-runtime") },
        { find: "react/jsx-dev-runtime", replacement: path.join(desktopModules, "react/jsx-dev-runtime") },
        { find: "react-dom/client", replacement: path.join(desktopModules, "react-dom/client") },
        { find: "react-dom", replacement: path.join(desktopModules, "react-dom") },
        { find: "react", replacement: path.join(desktopModules, "react") },
        { find: "react-router", replacement: path.join(desktopModules, "react-router") },
        { find: "@tanstack/react-query", replacement: path.join(desktopModules, "@tanstack/react-query") },
        { find: "@tauri-apps/api", replacement: path.join(desktopModules, "@tauri-apps/api") },
        { find: "@tauri-apps/plugin-dialog", replacement: path.join(desktopModules, "@tauri-apps/plugin-dialog") },
        { find: "@testing-library/react", replacement: path.join(desktopModules, "@testing-library/react") },
        { find: "@testing-library/jest-dom", replacement: path.join(desktopModules, "@testing-library/jest-dom") },
        { find: "vitest", replacement: path.join(desktopModules, "vitest") },
      ],
      dedupe: ["react", "react-dom", "react-router", "@tanstack/react-query"],
    },
    server: {
      fs: {
        allow: [repoRoot],
      },
    },
    test: {
      environment: "jsdom",
      globals: true,
      setupFiles: ["../../tests/e2e/frontend/setup.ts"],
      include: relativeIncludes,
      ...(relativeExcludes.length > 0 ? { exclude: relativeExcludes } : {}),
    },
  });
}
