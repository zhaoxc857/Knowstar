/// <reference types="vitest/config" />
import { createE2EVitestConfig } from "./frontend/vitest.shared.ts";

const exclude = process.env.KS_E2E_BRIDGE_JSON
  ? []
  : ["../../tests/e2e/frontend/cross_layer*.test.tsx"];

export default createE2EVitestConfig(["../../tests/e2e/frontend/*.test.tsx"], exclude);
