import js from "@eslint/js";
import globals from "globals";
import reactHooks from "eslint-plugin-react-hooks";
import tseslint from "typescript-eslint";

export default tseslint.config(
  // Vite stages assets here and can remove the directory during a concurrent lint.
  { ignores: ["dist", ".dist-*/", "src-tauri", "node_modules"] },
  {
    files: ["**/*.{ts,tsx}"],
    extends: [js.configs.recommended, ...tseslint.configs.recommended],
    languageOptions: { ecmaVersion: 2022, globals: globals.browser },
    plugins: { "react-hooks": reactHooks },
    rules: {
      "react-hooks/rules-of-hooks": "error",
      "react-hooks/exhaustive-deps": "warn",
      "@typescript-eslint/no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    // The typed bridge and the opener plugin are the two raw IPC boundaries.
    ignores: ["src/lib/invoke.ts", "src/lib/external.ts"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          paths: [{
            name: "@tauri-apps/api/core",
            importNames: ["invoke"],
            message: "Use invokeCommand from @/lib/ipc for typed KnowStar commands.",
          }],
        },
      ],
    },
  },
);
