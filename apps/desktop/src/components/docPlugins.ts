/**
 * Remark AST plugins and citation extraction utilities for KnowStar Doc.
 */

import { unified } from "unified";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";

export type CalloutKind = "note" | "tip" | "important" | "warning" | "caution";

interface MdastNode {
  type: string;
  value?: string;
  lang?: string | null;
  children?: MdastNode[];
  position?: {
    start?: { offset?: number };
    end?: { offset?: number };
  };
  data?: {
    hName?: string;
    hProperties?: Record<string, string | number | boolean | undefined>;
    [key: string]: unknown;
  };
}

interface VFileLike {
  value?: string | Uint8Array;
}

const CITATION_REGEX = /\[\[cite:([^\]|\r\n]+?)(?:\|([^\]]*))?\]\]/g;
const CALLOUT_MARKER_REGEX = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?=$|[ \t\r\n])/i;
const QUESTION_OPEN_REGEX = /^:::question(?:[ \t]+[^\r\n]*)?$/i;
const QUESTION_CLOSE_REGEX = /^:::\s*$/;
const SKIP_CITATION_NODES = new Set(["code", "inlineCode", "math", "inlineMath", "html"]);

function getVFileText(file?: VFileLike): string | null {
  if (!file || file.value === undefined || file.value === null) return null;
  if (typeof file.value === "string") return file.value;
  if (typeof TextDecoder !== "undefined") {
    return new TextDecoder().decode(file.value);
  }
  return null;
}

export interface RemarkCitationsOptions {
  onExtractIds?: (ids: string[]) => void;
}

function splitCitationsInText(value: string, ids?: Set<string>): MdastNode[] | null {
  CITATION_REGEX.lastIndex = 0;
  let match: RegExpExecArray | null = CITATION_REGEX.exec(value);
  if (!match) return null;

  const out: MdastNode[] = [];
  let lastIndex = 0;

  while (match !== null) {
    const fullMatch = match[0];
    const rawId = match[1]?.trim() ?? "";
    const rawLabel = match[2]?.trim() ?? "";

    if (match.index > lastIndex) {
      out.push({ type: "text", value: value.slice(lastIndex, match.index) });
    }

    if (rawId.length > 0) {
      ids?.add(rawId);
      out.push({
        type: "ksCitation",
        data: {
          hName: "cite",
          hProperties: {
            "data-ks-cite": "true",
            "data-chunk-id": rawId,
            "data-label": rawLabel,
          },
        },
      });
    } else {
      out.push({ type: "text", value: fullMatch });
    }

    lastIndex = match.index + fullMatch.length;
    match = CITATION_REGEX.exec(value);
  }

  if (lastIndex < value.length) {
    out.push({ type: "text", value: value.slice(lastIndex) });
  }

  return out;
}

function walkCitations(node: MdastNode, ids?: Set<string>): void {
  if (SKIP_CITATION_NODES.has(node.type) || !Array.isArray(node.children)) {
    return;
  }

  const nextChildren: MdastNode[] = [];
  for (const child of node.children) {
    if (child.type === "text" && typeof child.value === "string") {
      const replacement = splitCitationsInText(child.value, ids);
      if (replacement) {
        nextChildren.push(...replacement);
        continue;
      }
    } else {
      walkCitations(child, ids);
    }
    nextChildren.push(child);
  }
  node.children = nextChildren;
}

/**
 * Remark plugin parsing `[[cite:<chunkId>|<displayLabel>]]` strictly outside
 * `code`, `inlineCode`, `math`, `inlineMath`, and `html` nodes.
 * Must run AFTER `remarkMath`.
 */
export function remarkKnowStarCitations(options?: RemarkCitationsOptions) {
  return (tree: MdastNode) => {
    const ids = options?.onExtractIds ? new Set<string>() : undefined;
    walkCitations(tree, ids);
    if (ids && options?.onExtractIds) {
      options.onExtractIds(Array.from(ids));
    }
  };
}

function collectInlinePlainText(node: MdastNode): string {
  if (node.type === "break") return "\n";
  if (typeof node.value === "string") return node.value;
  if (!Array.isArray(node.children)) return "";
  return node.children.map(collectInlinePlainText).join("");
}

function walkCallouts(node: MdastNode): void {
  if (!Array.isArray(node.children)) return;

  for (const child of node.children) {
    if (child.type === "blockquote" && Array.isArray(child.children) && child.children.length > 0) {
      const firstPara = child.children[0];
      if (firstPara?.type === "paragraph" && Array.isArray(firstPara.children) && firstPara.children.length > 0) {
        const firstInline = firstPara.children[0];
        if (firstInline?.type === "text" && typeof firstInline.value === "string") {
          const markerMatch = CALLOUT_MARKER_REGEX.exec(firstInline.value);
          if (markerMatch) {
            const kind = markerMatch[1].toLowerCase() as CalloutKind;
            firstInline.value = firstInline.value.slice(markerMatch[0].length);

            const titleParts: string[] = [];
            let consumeCount = 0;

            for (let idx = 0; idx < firstPara.children.length; idx += 1) {
              const inlineNode = firstPara.children[idx];
              if (inlineNode.type === "break") {
                consumeCount = idx + 1;
                break;
              }
              if (inlineNode.type === "text" && typeof inlineNode.value === "string") {
                const nlMatch = /\r?\n/.exec(inlineNode.value);
                if (nlMatch) {
                  titleParts.push(inlineNode.value.slice(0, nlMatch.index));
                  const rest = inlineNode.value.slice(nlMatch.index + nlMatch[0].length);
                  if (rest.length > 0) {
                    inlineNode.value = rest;
                    consumeCount = idx;
                  } else {
                    consumeCount = idx + 1;
                  }
                  break;
                }
                titleParts.push(inlineNode.value);
                consumeCount = idx + 1;
              } else {
                const inlineText = collectInlinePlainText(inlineNode);
                const nlMatch = /\r?\n/.exec(inlineText);
                if (nlMatch) {
                  titleParts.push(inlineText.slice(0, nlMatch.index));
                  consumeCount = idx + 1;
                  break;
                }
                titleParts.push(inlineText);
                consumeCount = idx + 1;
              }
            }

            if (consumeCount > 0) {
              firstPara.children.splice(0, consumeCount);
            }
            if (firstPara.children[0]?.type === "break") {
              firstPara.children.shift();
            }

            const customTitle = titleParts.join("").trim();

            if (firstPara.children.length === 0) {
              child.children.shift();
            }

            child.data = {
              ...child.data,
              hName: "blockquote",
              hProperties: {
                ...(child.data?.hProperties ?? {}),
                "data-callout": kind,
                ...(customTitle ? { "data-callout-title": customTitle } : {}),
              },
            };
          }
        }
      }
    }

    walkCallouts(child);
  }
}

/**
 * Remark plugin transforming GitHub-style alerts:
 * `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`
 * with optional custom title on the marker line.
 */
export function remarkGitHubCallouts() {
  return (tree: MdastNode) => {
    walkCallouts(tree);
  };
}

function collectNodePlainText(node: MdastNode): string {
  if (typeof node.value === "string") return node.value;
  if (!Array.isArray(node.children)) return "";
  return node.children.map(collectNodePlainText).join("\n");
}

function stripBlockquoteMarkers(raw: string, depth: number): string {
  if (depth <= 0) return raw;
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  return lines
    .map((line) => {
      let out = line;
      for (let d = 0; d < depth; d += 1) {
        out = out.replace(/^[ \t]*>[ \t]?/, "");
      }
      return out;
    })
    .join("\n");
}

function stripQuestionFences(raw: string, blockquoteDepth = 0): string {
  const unquoted = stripBlockquoteMarkers(raw, blockquoteDepth);
  const lines = unquoted.replace(/\r\n/g, "\n").split("\n");
  if (lines.length > 0 && QUESTION_OPEN_REGEX.test(lines[0].trim())) {
    lines.shift();
  }
  if (lines.length > 0 && QUESTION_CLOSE_REGEX.test(lines[lines.length - 1].trim())) {
    lines.pop();
  }
  return lines.join("\n").trim();
}

function walkQuestionDirectives(
  node: MdastNode,
  sourceText: string | null,
  blockquoteDepth = 0,
): void {
  if (!Array.isArray(node.children)) return;
  if (node.type === "code" || node.type === "inlineCode") return;

  const nextChildren: MdastNode[] = [];
  const children = node.children;
  let i = 0;

  while (i < children.length) {
    const child = children[i];
    if (child.type === "paragraph") {
      const paraText = collectNodePlainText(child).trim();
      const lines = paraText.replace(/\r\n/g, "\n").split("\n");
      if (lines.length > 0 && QUESTION_OPEN_REGEX.test(lines[0].trim())) {
        // Case 1: Single paragraph contains both opening and closing `:::`
        if (lines.length >= 2 && QUESTION_CLOSE_REGEX.test(lines[lines.length - 1].trim())) {
          const startOffset = child.position?.start?.offset;
          const endOffset = child.position?.end?.offset;
          const raw =
            sourceText !== null && startOffset !== undefined && endOffset !== undefined
              ? sourceText.slice(startOffset, endOffset)
              : paraText;
          nextChildren.push({
            type: "code",
            lang: "ks-question",
            value: stripQuestionFences(raw, blockquoteDepth),
          });
          i += 1;
          continue;
        }

        // Case 2: Multi-block directive ending with a non-code block whose last line is `:::`
        let endIdx = -1;
        for (let j = i + 1; j < children.length; j += 1) {
          const candidate = children[j];
          if (candidate.type === "code" || candidate.type === "html") {
            continue;
          }
          const cLines = collectNodePlainText(candidate).trim().replace(/\r\n/g, "\n").split("\n");
          if (cLines.length > 0 && QUESTION_OPEN_REGEX.test(cLines[0].trim())) {
            break;
          }
          if (cLines.length > 0 && QUESTION_CLOSE_REGEX.test(cLines[cLines.length - 1].trim())) {
            endIdx = j;
            break;
          }
        }

        if (endIdx !== -1) {
          const startOffset = child.position?.start?.offset;
          const endOffset = children[endIdx].position?.end?.offset;
          const raw =
            sourceText !== null && startOffset !== undefined && endOffset !== undefined
              ? sourceText.slice(startOffset, endOffset)
              : children
                  .slice(i, endIdx + 1)
                  .map(collectNodePlainText)
                  .join("\n\n");
          nextChildren.push({
            type: "code",
            lang: "ks-question",
            value: stripQuestionFences(raw, blockquoteDepth),
          });
          i = endIdx + 1;
          continue;
        }
      }
    }

    const childDepth = child.type === "blockquote" ? blockquoteDepth + 1 : blockquoteDepth;
    walkQuestionDirectives(child, sourceText, childDepth);
    nextChildren.push(child);
    i += 1;
  }

  node.children = nextChildren;
}

/**
 * Remark plugin converting `:::question ... :::` containers into
 * `code` nodes with `lang: "ks-question"`.
 */
export function remarkQuestionDirectives() {
  return (tree: MdastNode, file?: VFileLike) => {
    walkQuestionDirectives(tree, getVFileText(file));
  };
}

const citationExtractorProcessor = unified()
  .use(remarkParse)
  .use(remarkGfm)
  .use(remarkMath);

const MERMAID_FIRST_LINE_RE =
  /^(?:flowchart|graph|sequenceDiagram|classDiagram|stateDiagram(?:-v2)?|erDiagram|mindmap|gantt|pie|gitGraph|timeline|journey|quadrantChart|sankey-beta|xychart-beta)\b/;

function splitInlineCodeSegments(line: string): Array<{ text: string; isCode: boolean }> {
  const segments: Array<{ text: string; isCode: boolean }> = [];
  let i = 0;
  let plainStart = 0;

  while (i < line.length) {
    if (line[i] === "`") {
      let ticks = 0;
      while (i + ticks < line.length && line[i + ticks] === "`") {
        ticks += 1;
      }
      const closer = "`".repeat(ticks);
      const closeIdx = line.indexOf(closer, i + ticks);
      if (closeIdx !== -1) {
        if (i > plainStart) {
          segments.push({ text: line.slice(plainStart, i), isCode: false });
        }
        const end = closeIdx + ticks;
        segments.push({ text: line.slice(i, end), isCode: true });
        i = end;
        plainStart = end;
        continue;
      }
      i += ticks;
      continue;
    }
    i += 1;
  }

  if (plainStart < line.length) {
    segments.push({ text: line.slice(plainStart), isCode: false });
  }
  return segments;
}

const R_LATEX_CMDS = ["ight", "ho", "angle", "ceil", "floor", "m{", "ef", "eq", "em"];
const T_LATEX_CMDS = [
  "imes",
  "ext",
  "heta",
  "au",
  "ilde",
  "riangle",
  "op",
  "frac",
  "o ",
  "o$",
  "o\\",
  "an",
  "anh",
];

function isAsciiLetter(ch: string | undefined): boolean {
  return ch !== undefined && ((ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z"));
}

/**
 * Restores LaTeX commands corrupted when an LLM emitted single-escaped JSON strings
 * (`\frac` -> `\x0crac`, `\beta` -> `\x08eta`, `\times` -> `\times`, `\right` -> `\x0dight`).
 * Intentionally never rewrites `\n` (`\x0a`) so `\not` / `\nothing` and prose newlines stay safe.
 */
export function repairJsonLatexControlChars(input: string): string {
  if (
    !input.includes("\x0c") &&
    !input.includes("\x08") &&
    !input.includes("\t") &&
    !input.includes("\r")
  ) {
    return input;
  }
  let out = "";
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    const rest = input.slice(i + 1);
    if (ch === "\x0c" && isAsciiLetter(rest[0])) {
      out += "\\f";
    } else if (ch === "\x08" && isAsciiLetter(rest[0])) {
      out += "\\b";
    } else if (ch === "\r" && !rest.startsWith("\n")) {
      out += R_LATEX_CMDS.some((p) => rest.startsWith(p)) ? "\\r" : ch;
    } else if (ch === "\t") {
      out += T_LATEX_CMDS.some((p) => rest.startsWith(p)) ? "\\t" : ch;
    } else {
      out += ch;
    }
  }
  return out;
}

function formatNormalizedCitation(body: string): string | null {
  if (body.includes("]") || body.includes("\n") || body.includes("\r")) {
    return null;
  }
  const pipeIdx = body.indexOf("|");
  const id = (pipeIdx === -1 ? body : body.slice(0, pipeIdx)).trim();
  if (id.length === 0) return null;
  if (pipeIdx === -1) {
    return `[[cite:${id}]]`;
  }
  const label = body.slice(pipeIdx + 1).trim();
  return `[[cite:${id}|${label}]]`;
}

function rescueStandaloneMathCitations(segment: string): string {
  if (!segment.includes("[[cite:") || !segment.includes("$")) {
    return segment;
  }
  let out = "";
  let rest = segment;
  while (rest.length > 0) {
    const dollarIdx = rest.indexOf("$");
    if (dollarIdx === -1) {
      out += rest;
      break;
    }
    out += rest.slice(0, dollarIdx);
    const afterOpen = rest.slice(dollarIdx + 1);
    if (afterOpen.startsWith("$")) {
      out += "$$";
      rest = afterOpen.slice(1);
      continue;
    }
    const closeRel = afterOpen.indexOf("$");
    if (closeRel !== -1) {
      const inner = afterOpen.slice(0, closeRel).trim();
      let rescued: string | null = null;
      if (inner.startsWith("\\left[") && inner.endsWith("\\right]")) {
        const citeInner = inner.slice("\\left[".length, inner.length - "\\right]".length).trim();
        if (citeInner.startsWith("[[cite:") && citeInner.endsWith("]]")) {
          rescued = formatNormalizedCitation(citeInner.slice("[[cite:".length, -2));
        } else if (citeInner.startsWith("[cite:") && citeInner.endsWith("]")) {
          rescued = formatNormalizedCitation(citeInner.slice("[cite:".length, -1));
        }
      } else if (inner.startsWith("[[cite:") && inner.endsWith("]]")) {
        rescued = formatNormalizedCitation(inner.slice("[[cite:".length, -2));
      }
      if (rescued !== null) {
        out += rescued;
        rest = afterOpen.slice(closeRel + 1);
        continue;
      }
    }
    out += "$";
    rest = afterOpen;
  }
  return out;
}

function normalizeInlineMathLine(line: string): string {
  if (!line.includes("\\(") && !line.includes("\\[") && !line.includes("[[cite:")) {
    return line;
  }
  return splitInlineCodeSegments(line)
    .map((seg) => {
      if (seg.isCode) return seg.text;
      let s = rescueStandaloneMathCitations(seg.text);
      // Convert inline `\[ ... \]` on a single line into `$$...$$`
      s = s.replace(/\\\[([^\r\n]+?)\\\]/g, (_m, inner: string) => `$$${inner.trim()}$$`);
      // Convert inline `\( ... \)` into `$...$`
      s = s.replace(/\\\(([^\r\n]+?)\\\)/g, (_m, inner: string) => `$${inner.trim()}$`);
      return s;
    })
    .join("");
}

function splitMathLinePrefix(line: string): {
  openPrefix: string;
  contPrefix: string;
  rest: string;
} {
  let pos = 0;
  let openPrefix = "";
  let contPrefix = "";

  while (pos < line.length) {
    const wsMatch = /^[ \t]+/.exec(line.slice(pos));
    if (wsMatch) {
      openPrefix += wsMatch[0];
      contPrefix += wsMatch[0];
      pos += wsMatch[0].length;
    }

    const tail = line.slice(pos);
    const bqMatch = /^>[ \t]?/.exec(tail);
    if (bqMatch) {
      openPrefix += bqMatch[0];
      contPrefix += bqMatch[0];
      pos += bqMatch[0].length;
      continue;
    }

    const listMatch = /^(?:[-*+]|\d{1,9}[.)])[ \t]+/.exec(tail);
    if (listMatch) {
      openPrefix += listMatch[0];
      contPrefix += " ".repeat(listMatch[0].length);
      pos += listMatch[0].length;
      continue;
    }

    break;
  }

  return { openPrefix, contPrefix, rest: line.slice(pos) };
}

/**
 * Deterministically normalizes LLM-generated KnowStar Doc Markdown before remark parsing:
 * - Repairs single-escaped JSON LaTeX control chars (`\x0c`, `\x08`, `\r`, `\t`)
 * - Converts LaTeX `\(...\)` and `\[...\]` (including inside blockquotes and lists) to `$...$` / `$$...$$`
 * - Rescues standalone `$\left[[cite:id|label]\right]$` and `$[[cite:id|label]]$` wrappers back to `[[cite:id|label]]`
 * - Tags unlabeled Mermaid fences as ```` ```mermaid ````
 * Preserves fenced code blocks, 4-space indented code blocks, and inline code spans verbatim.
 */
export function normalizeKnowStarMarkdown(markdown: string): string {
  const repaired = repairJsonLatexControlChars(markdown);
  const normalized = repaired.replace(/\r\n/g, "\n");
  if (
    !normalized.includes("\\(") &&
    !normalized.includes("\\[") &&
    !normalized.includes("\\]") &&
    !normalized.includes("[[cite:") &&
    !normalized.includes("```")
  ) {
    return normalized;
  }

  const lines = normalized.split("\n");
  const out: string[] = [];
  let i = 0;
  let prevBlank = true;

  while (i < lines.length) {
    const line = lines[i];
    const trimmedStart = line.trimStart();

    // 1. Fenced code block (``` or ~~~)
    const fenceMatch = /^(`{3,}|~{3,})(.*)$/.exec(trimmedStart);
    if (fenceMatch) {
      const fence = fenceMatch[1];
      const fenceCh = fence[0];
      const fenceLen = fence.length;
      const info = fenceMatch[2].trim();
      const bodyLines: string[] = [];
      let j = i + 1;
      let closed = false;
      while (j < lines.length) {
        const cand = lines[j].trimStart();
        if (cand.startsWith(fenceCh.repeat(fenceLen)) && cand.slice(fenceLen).replaceAll(fenceCh, "").trim() === "") {
          closed = true;
          break;
        }
        bodyLines.push(lines[j]);
        j += 1;
      }

      const firstNonEmpty = bodyLines.find((l) => l.trim().length > 0)?.trim() ?? "";
      if (!info && fenceCh === "`" && MERMAID_FIRST_LINE_RE.test(firstNonEmpty)) {
        const indent = line.slice(0, line.length - trimmedStart.length);
        out.push(`${indent}${fence}mermaid`);
      } else {
        out.push(line);
      }
      out.push(...bodyLines);
      if (closed) {
        out.push(lines[j]);
        i = j + 1;
      } else {
        i = lines.length;
      }
      prevBlank = false;
      continue;
    }

    // 2. 4-space / tab indented code block after blank line
    if (prevBlank && (line.startsWith("    ") || line.startsWith("\t"))) {
      out.push(line);
      let j = i + 1;
      while (j < lines.length) {
        const next = lines[j];
        if (!next.trim() || next.startsWith("    ") || next.startsWith("\t")) {
          out.push(next);
          j += 1;
        } else {
          break;
        }
      }
      i = j;
      prevBlank = false;
      continue;
    }

    // 3. Multi-line `\[ ... \]` display math block (supporting blockquote `> ` and list prefixes)
    const { openPrefix, contPrefix, rest: afterPrefix } = splitMathLinePrefix(line);
    if (afterPrefix.startsWith("\\[")) {
      const afterOpen = afterPrefix.slice(2);
      const sameLineClose = afterOpen.indexOf("\\]");
      if (sameLineClose !== -1) {
        const inner = afterOpen.slice(0, sameLineClose).trim();
        const rest = afterOpen.slice(sameLineClose + 2);
        out.push(`${openPrefix}$$${inner}$$${normalizeInlineMathLine(rest)}`);
        i += 1;
        prevBlank = false;
        continue;
      }

      // Scan ahead for matching `\]`
      let closeIdx = -1;
      let closePos = -1;
      for (let j = i + 1; j < lines.length; j += 1) {
        const pos = lines[j].indexOf("\\]");
        if (pos !== -1) {
          closeIdx = j;
          closePos = pos;
          break;
        }
      }

      if (closeIdx !== -1) {
        out.push(`${openPrefix}$$`);
        if (afterOpen.trim().length > 0) {
          out.push(`${contPrefix}${afterOpen.trim()}`);
        }
        for (let k = i + 1; k < closeIdx; k += 1) {
          out.push(lines[k]);
        }
        const closeLine = lines[closeIdx];
        const beforeClose = closeLine.slice(0, closePos);
        const afterClose = closeLine.slice(closePos + 2);
        const strippedBefore = beforeClose.replace(/^[ \t]*(?:>[ \t]?)*/, "").trim();
        if (strippedBefore.length > 0) {
          out.push(`${contPrefix}${strippedBefore}`);
        }
        out.push(`${contPrefix}$$${normalizeInlineMathLine(afterClose)}`);
        i = closeIdx + 1;
        prevBlank = false;
        continue;
      }
    }

    out.push(normalizeInlineMathLine(line));
    prevBlank = line.trim().length === 0;
    i += 1;
  }

  return out.join("\n");
}

/**
 * Extracts unique `[[cite:<chunkId>|...]]` IDs from Markdown using the exact same
 * unified/remark pipeline as `DocRenderer`, skipping `code` (fenced and 4-space indented),
 * `inlineCode`, `math`, `inlineMath`, `html` blocks, and `:::question` containers.
 */
export function extractDocCitationIds(markdown: string): string[] {
  const normalized = normalizeKnowStarMarkdown(markdown);
  if (!normalized.includes("[[cite:")) return [];
  const file = { value: normalized };
  const tree = citationExtractorProcessor.parse(normalized);
  citationExtractorProcessor.runSync(
    tree,
    file as unknown as Parameters<typeof citationExtractorProcessor.runSync>[1],
  );
  const mdast = tree as unknown as MdastNode;
  remarkQuestionDirectives()(mdast, file);
  remarkGitHubCallouts()(mdast);
  let extracted: string[] = [];
  remarkKnowStarCitations({
    onExtractIds: (ids) => {
      extracted = ids;
    },
  })(mdast);
  return extracted;
}
