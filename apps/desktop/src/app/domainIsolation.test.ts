import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const SRC_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const RESEARCH_DIRS = ["features/research"] as const;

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

const RESEARCH_FORBIDDEN_TARGETS = [
  ...LEARNING_DIRS,
] as const;

const LEARNING_FORBIDDEN_TARGETS = [
  ...RESEARCH_DIRS,
  "lib/researchWorkbenchIpc",
] as const;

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

function collectCrossDomainViolations(
  sourceDirs: readonly string[],
  forbiddenPrefixes: readonly string[],
): string[] {
  const violations: string[] = [];
  for (const dir of sourceDirs) {
    const files = walkTsFiles(path.join(SRC_ROOT, dir));
    for (const filePath of files) {
      const relFile = path.relative(SRC_ROOT, filePath).replace(/\\/g, "/");
      const content = fs.readFileSync(filePath, "utf8");
      for (const spec of extractImportSpecifiers(content)) {
        const resolved = resolveImportToSrcRelative(filePath, spec);
        if (!resolved) continue;
        for (const forbidden of forbiddenPrefixes) {
          if (matchesPrefix(resolved, forbidden)) {
            violations.push(`${relFile} -> ${spec} (resolved: ${resolved})`);
          }
        }
      }
    }
  }
  return violations;
}

describe("frontend domain isolation boundary (Research <-> Learning)", () => {
  it("keeps Research completely independent from Learning feature modules", () => {
    const researchFiles = RESEARCH_DIRS.flatMap((d) => walkTsFiles(path.join(SRC_ROOT, d)));
    expect(researchFiles.length).toBeGreaterThan(0);

    const violations = collectCrossDomainViolations(RESEARCH_DIRS, RESEARCH_FORBIDDEN_TARGETS);
    expect(violations).toEqual([]);
  });

  it("keeps Learning completely independent from Research feature modules", () => {
    const learningFiles = LEARNING_DIRS.flatMap((d) => walkTsFiles(path.join(SRC_ROOT, d)));
    expect(learningFiles.length).toBeGreaterThan(0);

    const violations = collectCrossDomainViolations(LEARNING_DIRS, LEARNING_FORBIDDEN_TARGETS);
    expect(violations).toEqual([]);
  });
});
