/// <reference types="vitest/config" />
import { createE2EVitestConfig } from "./frontend/vitest.shared";

export default createE2EVitestConfig(["../../tests/e2e/frontend/research_views.test.tsx"]);
