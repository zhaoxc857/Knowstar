/// <reference types="vitest/config" />
import { createE2EVitestConfig } from "./frontend/vitest.shared";

export default createE2EVitestConfig([
  "../../tests/e2e/frontend/m0_baseline.test.tsx",
  "../../tests/e2e/frontend/m1_views.test.tsx",
]);
