import type { ResolvedChunk } from "@/lib/ipc";

function countRun(str: string, idx: number, ch: string): number {
  let n = 0;
  while (idx + n < str.length && str[idx + n] === ch) {
    n += 1;
  }
  return n;
}

function isEscaped(str: string, idx: number): boolean {
  let backslashes = 0;
  let p = idx - 1;
  while (p >= 0 && str[p] === "\\") {
    backslashes += 1;
    p -= 1;
  }
  return backslashes % 2 === 1;
}

function findClosingMath(line: string, startPos: number, dollarLen: number): number {
  let pos = startPos;
  while (pos < line.length) {
    if (line[pos] === "\\") {
      pos += 2;
      continue;
    }
    if (line[pos] === "$") {
      const run = countRun(line, pos, "$");
      if (run === dollarLen) {
        return pos;
      }
      pos += run;
    } else {
      pos += 1;
    }
  }
  return -1;
}

function parseSingleCiteAt(
  line: string,
  idx: number,
): { consumed: number; id: string; label: string | null } | null {
  if (!line.startsWith("[cite:", idx)) return null;
  if (idx > 0 && line[idx - 1] === "[") return null;
  const afterStart = idx + 6;
  const endIdx = line.indexOf("]", afterStart);
  if (endIdx === -1) return null;
  const inner = line.slice(afterStart, endIdx);
  if (inner.includes("\n") || inner.includes("\r") || inner.includes("[")) return null;
  const pipeIdx = inner.indexOf("|");
  const rawId = (pipeIdx === -1 ? inner : inner.slice(0, pipeIdx)).trim();
  if (!rawId) return null;
  const rawLabel = pipeIdx === -1 ? "" : inner.slice(pipeIdx + 1).trim();
  return {
    consumed: endIdx - idx + 1,
    id: rawId,
    label: rawLabel || null,
  };
}

function normalizeLineSingleCites(
  line: string,
  startInDisplayMath: boolean,
): { text: string; inDisplayMath: boolean } {
  let mode: "text" | "code" | "inlineMath" | "displayMath" = startInDisplayMath
    ? "displayMath"
    : "text";
  let codeTicks = 0;
  let out = "";
  let i = 0;

  while (i < line.length) {
    if (mode === "text") {
      if (line[i] === "`") {
        const ticks = countRun(line, i, "`");
        out += line.slice(i, i + ticks);
        i += ticks;
        codeTicks = ticks;
        mode = "code";
        continue;
      }
      if (line[i] === "$" && !isEscaped(line, i)) {
        const run = countRun(line, i, "$");
        if (run === 2 && findClosingMath(line, i + 2, 2) !== -1) {
          out += "$$";
          i += 2;
          mode = "displayMath";
          continue;
        }
        if (run === 1 && findClosingMath(line, i + 1, 1) !== -1) {
          out += "$";
          i += 1;
          mode = "inlineMath";
          continue;
        }
        out += line.slice(i, i + run);
        i += run;
        continue;
      }
      if (line.startsWith("[[cite:", i)) {
        const closeIdx = line.indexOf("]]", i + 7);
        if (closeIdx !== -1) {
          const inner = line.slice(i + 7, closeIdx);
          if (
            !inner.includes("[") &&
            !inner.includes("]") &&
            !inner.includes("\n") &&
            !inner.includes("\r")
          ) {
            out += line.slice(i, closeIdx + 2);
            i = closeIdx + 2;
            continue;
          }
        }
      }
      if (line[i] === "[") {
        const parsed = parseSingleCiteAt(line, i);
        if (parsed) {
          out += parsed.label
            ? `[[cite:${parsed.id}|${parsed.label}]]`
            : `[[cite:${parsed.id}]]`;
          i += parsed.consumed;
          continue;
        }
      }
      out += line[i];
      i += 1;
      continue;
    }

    if (mode === "code") {
      if (line[i] === "`") {
        const run = countRun(line, i, "`");
        out += line.slice(i, i + run);
        i += run;
        if (run === codeTicks) {
          mode = "text";
        }
        continue;
      }
      out += line[i];
      i += 1;
      continue;
    }

    if (mode === "inlineMath") {
      if (line[i] === "$" && !isEscaped(line, i)) {
        out += "$";
        i += 1;
        mode = "text";
        continue;
      }
      out += line[i];
      i += 1;
      continue;
    }

    // displayMath
    if (line[i] === "$" && !isEscaped(line, i) && line[i + 1] === "$") {
      out += "$$";
      i += 2;
      mode = "text";
      continue;
    }
    out += line[i];
    i += 1;
  }

  return {
    text: out,
    inDisplayMath: mode === "displayMath",
  };
}

function startsWithListMarker(trimmedStart: string): boolean {
  return /^(?:[-*+]|\d{1,9}[.)])[ \t]/.test(trimmedStart);
}

/**
 * Converts single-bracket `[cite:chunkId]` / `[cite:chunkId|label]` outside
 * fenced/indented code and `$...$`/`$$...$$` math to `[[cite:...]]` so
 * `DocRenderer`'s `remarkKnowStarCitations` renders clickable `CitationLink`s.
 */
export function normalizeTutorCitations(markdown: string): string {
  if (!markdown.includes("[cite:")) {
    return markdown;
  }
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let inFence = false;
  let fenceChar = "";
  let fenceLen = 0;
  let prevBlank = true;
  let inList = false;
  let inDisplayMath = false;
  let displayMathStandalone = false;

  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trimStart();

    if (inDisplayMath) {
      if (displayMathStandalone) {
        out.push(line);
        if (line.trim() === "$$") {
          inDisplayMath = false;
          displayMathStandalone = false;
        }
        prevBlank = false;
        i += 1;
        continue;
      }
      const res = normalizeLineSingleCites(line, true);
      out.push(res.text);
      inDisplayMath = res.inDisplayMath;
      prevBlank = !inDisplayMath && line.trim() === "";
      i += 1;
      continue;
    }

    if (!inFence) {
      const ch = trimmed[0];
      if ((ch === "`" || ch === "~") && countRun(trimmed, 0, ch) >= 3) {
        const len = countRun(trimmed, 0, ch);
        if (!(ch === "`" && trimmed.slice(len).includes("`"))) {
          inFence = true;
          fenceChar = ch;
          fenceLen = len;
          out.push(line);
          prevBlank = false;
          if (line.length === trimmed.length) {
            inList = false;
          }
          i += 1;
          continue;
        }
      }
      if (
        prevBlank &&
        (line.startsWith("    ") || line.startsWith("\t")) &&
        !(inList && startsWithListMarker(trimmed))
      ) {
        out.push(line);
        i += 1;
        while (i < lines.length) {
          const next = lines[i];
          if (next.trim() === "" || next.startsWith("    ") || next.startsWith("\t")) {
            out.push(next);
            i += 1;
          } else {
            break;
          }
        }
        prevBlank = false;
        continue;
      }
      if (line.trim() === "$$") {
        out.push(line);
        inDisplayMath = true;
        displayMathStandalone = true;
        prevBlank = false;
        if (line.length === trimmed.length) {
          inList = false;
        }
        i += 1;
        continue;
      }
      if (trimmed.startsWith("$$")) {
        const openEnd = line.length - trimmed.length + 2;
        if (findClosingMath(line, openEnd, 2) === -1) {
          out.push(line);
          inDisplayMath = true;
          displayMathStandalone = false;
          prevBlank = false;
          if (line.length === trimmed.length) {
            inList = false;
          }
          i += 1;
          continue;
        }
      }
      out.push(normalizeLineSingleCites(line, false).text);
      const isBlank = line.trim() === "";
      const isIndented = line.length > trimmed.length;
      if (startsWithListMarker(trimmed) && (inList || (!line.startsWith("    ") && !line.startsWith("\t")))) {
        inList = true;
      } else if (!isBlank && !isIndented) {
        inList = false;
      }
      prevBlank = isBlank;
      i += 1;
    } else {
      out.push(line);
      if (
        trimmed[0] === fenceChar &&
        countRun(trimmed, 0, fenceChar) >= fenceLen &&
        trimmed.slice(countRun(trimmed, 0, fenceChar)).trim() === ""
      ) {
        inFence = false;
      }
      prevBlank = false;
      i += 1;
    }
  }

  return out.join("\n");
}

export function parseCitationsJson(raw: string | null | undefined): ResolvedChunk[] {
  if (!raw || !raw.trim()) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return parsed.filter(
        (item): item is ResolvedChunk =>
          typeof item === "object" &&
          item !== null &&
          typeof (item as ResolvedChunk).chunkId === "string" &&
          typeof (item as ResolvedChunk).materialId === "string",
      );
    }
    if (typeof parsed === "object" && parsed !== null) {
      return Object.values(parsed as Record<string, ResolvedChunk>).filter(
        (item): item is ResolvedChunk =>
          typeof item === "object" &&
          item !== null &&
          typeof item.chunkId === "string" &&
          typeof item.materialId === "string",
      );
    }
    return [];
  } catch {
    return [];
  }
}

export function toCitationMap(chunks: ResolvedChunk[]): Record<string, ResolvedChunk> {
  const map: Record<string, ResolvedChunk> = {};
  for (const ch of chunks) {
    map[ch.chunkId] = ch;
  }
  return map;
}
