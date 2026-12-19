import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const SRC_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const RESEARCH_DIRS = ["features/research"] as const;
const RESEARCH_LIB_FILE_PREFIX = "research";

const LEARNING_DIRS = [
  "features/courses",
  "features/plans",
  "features/singlefile",
  "features/practice",
  "features/mistakes",
  "features/review",
  "features/preview",
  "features/tutor",
  "features/playground",
  "components/learning",
] as const;
const LEARNING_LIB_FILE_PREFIX = "learning";

const RESEARCH_FORBIDDEN_TARGETS = [
  ...LEARNING_DIRS,
  "lib/learningCacheSync",
  "lib/learningShortcuts",
  "lib/learningNavigation",
] as const;

const RESEARCH_FORBIDDEN_WILDCARD_PREFIXES = ["lib/learning"] as const;

const LEARNING_FORBIDDEN_TARGETS = [
  ...RESEARCH_DIRS,
  "lib/researchWorkbenchIpc",
  "lib/researchCacheSync",
  "lib/researchShortcuts",
  "lib/researchFormatters",
] as const;

const LEARNING_FORBIDDEN_WILDCARD_PREFIXES = ["lib/research"] as const;

function walkTsFiles(dirPath: string): string[] {
  if (!fs.existsSync(dirPath)) return [];
  const out: string[] = [];
  for (const entry of fs.readdirSync(dirPath, { withFileTypes: true })) {
    const full = path.join(dirPath, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkTsFiles(full));
    } else if (/\.(ts|tsx)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function collectPrefixedLibFiles(filePrefix: string): string[] {
  const libDir = path.join(SRC_ROOT, "lib");
  if (!fs.existsSync(libDir)) return [];
  const out: string[] = [];
  for (const entry of fs.readdirSync(libDir, { withFileTypes: true })) {
    if (
      entry.isFile() &&
      entry.name.startsWith(filePrefix) &&
      /\.(ts|tsx)$/.test(entry.name)
    ) {
      out.push(path.join(libDir, entry.name));
    }
  }
  return out;
}

function stripComments(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/(^|[^:\\])\/\/[^\n]*/g, "$1");
}

function extractImportSpecifiers(source: string): string[] {
  const cleaned = stripComments(source);
  const specs: string[] = [];
  const patterns = [
    /(?:^|[;\n])\s*(?:import|export)\s+(?:type\s+)?[\s\S]*?\s+from\s+["']([^"']+)["']/gm,
    /(?:^|[;\n])\s*import\s+["']([^"']+)["']/gm,
    /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g,
  ];
  for (const re of patterns) {
    for (const match of cleaned.matchAll(re)) {
      if (match[1]) specs.push(match[1]);
    }
  }
  return specs;
}

function resolveImportToSrcRelative(filePath: string, specifier: string): string | null {
  if (specifier.startsWith("@/")) {
    return specifier.slice(2).replace(/\\/g, "/");
  }
  if (specifier.startsWith(".")) {
    const resolved = path.resolve(path.dirname(filePath), specifier);
    const rel = path.relative(SRC_ROOT, resolved).replace(/\\/g, "/");
    if (!rel.startsWith("..")) return rel;
  }
  return null;
}

function matchesPrefix(target: string, prefix: string): boolean {
  const normalizedTarget = target.replace(/\.(ts|tsx)$/, "");
  return normalizedTarget === prefix || normalizedTarget.startsWith(`${prefix}/`);
}

function isForbiddenTarget(
  target: string,
  forbiddenPrefixes: readonly string[],
  forbiddenWildcardPrefixes: readonly string[],
): boolean {
  const normalizedTarget = target.replace(/\.(ts|tsx)$/, "");
  if (forbiddenPrefixes.some((prefix) => matchesPrefix(target, prefix))) {
    return true;
  }
  return forbiddenWildcardPrefixes.some((wildcard) => normalizedTarget.startsWith(wildcard));
}

function collectCrossDomainViolationsFromFiles(
  files: readonly string[],
  forbiddenPrefixes: readonly string[],
  forbiddenWildcardPrefixes: readonly string[] = [],
): string[] {
  const violations: string[] = [];
  for (const filePath of files) {
    const relFile = path.relative(SRC_ROOT, filePath).replace(/\\/g, "/");
    const content = fs.readFileSync(filePath, "utf8");
    for (const spec of extractImportSpecifiers(content)) {
      const resolved = resolveImportToSrcRelative(filePath, spec);
      if (!resolved) continue;
      if (isForbiddenTarget(resolved, forbiddenPrefixes, forbiddenWildcardPrefixes)) {
        violations.push(`${relFile} -> ${spec} (resolved: ${resolved})`);
      }
    }
  }
  return violations;
}

describe("frontend domain isolation boundary (Research <-> Learning)", () => {
  it("keeps Research (features/research/** and lib/research*) completely independent from Learning modules and lib/learning*", () => {
    const researchFeatureFiles = RESEARCH_DIRS.flatMap((d) =>
      walkTsFiles(path.join(SRC_ROOT, d)),
    );
    const researchLibFiles = collectPrefixedLibFiles(RESEARCH_LIB_FILE_PREFIX);
    expect(researchFeatureFiles.length).toBeGreaterThan(0);
    expect(researchLibFiles.length).toBeGreaterThanOrEqual(4);

    const violations = collectCrossDomainViolationsFromFiles(
      [...researchFeatureFiles, ...researchLibFiles],
      RESEARCH_FORBIDDEN_TARGETS,
      RESEARCH_FORBIDDEN_WILDCARD_PREFIXES,
    );
    expect(violations).toEqual([]);
  });

  it("keeps Learning (features/**, components/learning/**, and lib/learning*) completely independent from Research modules and lib/research*", () => {
    const learningFeatureFiles = LEARNING_DIRS.flatMap((d) =>
      walkTsFiles(path.join(SRC_ROOT, d)),
    );
    const learningLibFiles = collectPrefixedLibFiles(LEARNING_LIB_FILE_PREFIX);
    expect(learningFeatureFiles.length).toBeGreaterThan(0);
    expect(learningLibFiles.length).toBeGreaterThanOrEqual(3);

    const violations = collectCrossDomainViolationsFromFiles(
      [...learningFeatureFiles, ...learningLibFiles],
      LEARNING_FORBIDDEN_TARGETS,
      LEARNING_FORBIDDEN_WILDCARD_PREFIXES,
    );
    expect(violations).toEqual([]);
  });

  it("flags synthetic cross-domain lib/learning* <-> lib/research* imports symmetrically while allowing neutral stores", () => {
    expect(
      isForbiddenTarget(
        "lib/learningCacheSync",
        RESEARCH_FORBIDDEN_TARGETS,
        RESEARCH_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "lib/learningShortcuts",
        RESEARCH_FORBIDDEN_TARGETS,
        RESEARCH_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "lib/learningNavigation",
        RESEARCH_FORBIDDEN_TARGETS,
        RESEARCH_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "stores/tutorDrawerStore",
        RESEARCH_FORBIDDEN_TARGETS,
        RESEARCH_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(false);

    expect(
      isForbiddenTarget(
        "lib/researchCacheSync",
        LEARNING_FORBIDDEN_TARGETS,
        LEARNING_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "lib/researchShortcuts",
        LEARNING_FORBIDDEN_TARGETS,
        LEARNING_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "lib/researchFormatters",
        LEARNING_FORBIDDEN_TARGETS,
        LEARNING_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
    expect(
      isForbiddenTarget(
        "lib/researchWorkbenchIpc",
        LEARNING_FORBIDDEN_TARGETS,
        LEARNING_FORBIDDEN_WILDCARD_PREFIXES,
      ),
    ).toBe(true);
  });
});
