/**
 * Remark AST plugins and citation extraction utilities for KnowStar Doc.
 */

import { unified } from "unified";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import type { QuestionKind } from "@/lib/ipc";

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
            data: { guideCandidate: node.type === "root" && /^:::question\r?\n[^\r\n]+\r?\n:::$/.test(raw) },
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

export interface GuideEntry {
  key: string;
  kind: QuestionKind;
  number: number;
}

const guideKinds: ReadonlySet<QuestionKind> = new Set([
  "mcq",
  "tf",
  "single_choice",
  "multi_choice",
  "fill_blank",
  "short_answer",
  "calculation",
  "proof",
]);

function guideEntry(raw: string, number: number): GuideEntry | undefined {
  try {
    const value = JSON.parse(raw);
    if (
      value &&
      Object.keys(value).every((k) =>
        ["cardKey", "type", "difficulty", "stem", "options"].includes(k),
      ) &&
      typeof value.cardKey === "string" &&
      value.cardKey.trim() &&
      typeof value.stem === "string" &&
      value.stem.trim() &&
      guideKinds.has(value.type) &&
      Array.isArray(value.options) &&
      value.options.every((o: unknown) => typeof o === "string" && o.trim())
    ) {
      return { key: value.cardKey, kind: value.type, number };
    }
  } catch {
    // Old YAML and malformed JSON stay static previews.
  }
}

// A page in a large review is a layout boundary. Keep headings and questions
// as direct children so outline destinations, focus and question order are
// available before the first scroll. Only validated root blocks end a page.
function groupReviewPages(children: MdastNode[]): MdastNode[] {
  const result: MdastNode[] = [];
  let page: MdastNode[] = [];
  for (const node of children) {
    if (node.type === "heading" || node.type === "guideQuestion" ||
        (node.type === "code" && node.lang === "ks-question")) {
      result.push(...page, node);
      page = [];
    } else {
      page.push(node);
      if (node.type === "reviewSource") {
        result.push({
          type: "studyPage",
          children: page,
          data: { hName: "div", hProperties: { "data-study-page": "" } },
        });
        page = [];
      }
    }
  }
  return result.concat(page);
}

// Only a standalone root paragraph in a verified publication may create a source.
// In particular, a fenced block's language or text in a question is never a marker.
export function remarkReviewSources() {
  return (tree: MdastNode, file?: VFileLike) => {
    const document = getVFileText(file);
    if (!document || !tree.children) return;
    let depth = 0;
    const entries: GuideEntry[] = [];
    for (const child of tree.children) {
      if (!depth && child.data?.guideCandidate && child.value) {
        const entry = guideEntry(child.value, entries.length + 1);
        if (entry) {
          entries.push(entry);
          child.data = {
            hName: "section",
            hProperties: { "data-guide-number": entry.number, "data-guide-raw": child.value },
          };
          child.type = "guideQuestion";
          child.children = [];
          delete child.value;
        }
      }
      if (child.type !== "paragraph") continue;
      const start = child.position?.start?.offset;
      const end = child.position?.end?.offset;
      if (start === undefined || end === undefined) continue;
      const lines = document.slice(start, end).split(/\r?\n/);
      if (!depth && lines[0] === ":::review-source" && lines.at(-1) === ":::") {
        try {
          const value = JSON.parse(lines.slice(1, -1).join("\n"));
          if (
            value && Object.keys(value).length === 1 &&
            Array.isArray(value.keys) && value.keys.length &&
            value.keys.every((key: unknown) => typeof key === "string" && key.trim())
          ) {
            child.type = "reviewSource";
            child.children = [];
            child.data = {
              hName: "section",
              hProperties: { "data-review-keys": JSON.stringify(value.keys) },
            };
            continue;
          }
        } catch {
          // An invalid directive stays plain Markdown.
        }
      }
      for (const line of lines) {
        if (/^:::\S/.test(line.trim())) depth++;
        else if (line.trim() === ":::" && depth) depth--;
      }
    }
    if (document.length >= 80_000 && tree.children.some(node => node.type === "reviewSource")) {
      tree.children = groupReviewPages(tree.children);
    }
    // One non-DOM wrapper shares one authorized read and the actual question
    // order with all cards. Fenced examples and nested containers never register.
    if (entries.length) {
      tree.children = [{
        type: "guide",
        data: { hName: "section", hProperties: { "data-guide-order": JSON.stringify(entries) } },
        children: tree.children,
      }];
    }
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

function parseFenceOpen(
  trimmedStart: string,
): { ch: "`" | "~"; len: number; info: string } | null {
  const m = /^(`{3,}|~{3,})(.*)$/.exec(trimmedStart);
  if (!m) return null;
  const ch = m[1][0] as "`" | "~";
  const len = m[1].length;
  const info = m[2].trim();
  if (ch === "`" && info.includes("`")) return null;
  return { ch, len, info };
}

function isFenceClose(trimmedStart: string, fenceCh: "`" | "~", openLen: number): boolean {
  let len = 0;
  while (len < trimmedStart.length && trimmedStart[len] === fenceCh) {
    len += 1;
  }
  return len >= openLen && trimmedStart.slice(len).trim() === "";
}

function splitLinesWithSep(input: string): Array<{ content: string; sep: string }> {
  const lines: Array<{ content: string; sep: string }> = [];
  let start = 0;
  while (start < input.length) {
    const nlIdx = input.indexOf("\n", start);
    if (nlIdx === -1) {
      lines.push({ content: input.slice(start), sep: "" });
      break;
    }
    if (nlIdx > start && input[nlIdx - 1] === "\r") {
      lines.push({ content: input.slice(start, nlIdx - 1), sep: "\r\n" });
    } else {
      lines.push({ content: input.slice(start, nlIdx), sep: "\n" });
    }
    start = nlIdx + 1;
  }
  if (lines.length === 0) {
    lines.push({ content: "", sep: "" });
  }
  return lines;
}

function repairLineLatexControlChars(line: string): string {
  if (
    !line.includes("\x0c") &&
    !line.includes("\x08") &&
    !line.includes("\t") &&
    !line.includes("\r")
  ) {
    return line;
  }
  // Preserve leading indentation verbatim so line-leading `\t` is never rewritten to `\\t`.
  let leadEnd = 0;
  while (leadEnd < line.length && (line[leadEnd] === " " || line[leadEnd] === "\t")) {
    leadEnd += 1;
  }
  let out = line.slice(0, leadEnd);
  for (let i = leadEnd; i < line.length; i += 1) {
    const ch = line[i];
    const rest = line.slice(i + 1);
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

/**
 * Restores LaTeX commands corrupted when an LLM emitted single-escaped JSON strings
 * (`\frac` -> `\x0crac`, `\beta` -> `\x08eta`, `\times` -> `\times`, `\right` -> `\x0dight`).
 * Intentionally never rewrites `\n` (`\x0a`) so `\not` / `\nothing` and prose newlines stay safe.
 * Skips fenced code blocks, indented code blocks, and leading line indentation.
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
  const lines = splitLinesWithSep(input);
  const out: string[] = [];
  let i = 0;
  let prevBlank = true;

  while (i < lines.length) {
    const { content, sep } = lines[i];
    const trimmedStart = content.trimStart();

    // 1. Skip fenced code blocks (``` or ~~~)
    const fence = parseFenceOpen(trimmedStart);
    if (fence) {
      out.push(content + sep);
      let j = i + 1;
      while (j < lines.length) {
        const next = lines[j];
        out.push(next.content + next.sep);
        if (isFenceClose(next.content.trimStart(), fence.ch, fence.len)) {
          j += 1;
          break;
        }
        j += 1;
      }
      i = j;
      prevBlank = false;
      continue;
    }

    // 2. Skip 4-space / tab-indented code blocks after blank line
    if (prevBlank && (content.startsWith("    ") || content.startsWith("\t"))) {
      out.push(content + sep);
      let j = i + 1;
      while (j < lines.length) {
        const next = lines[j];
        if (!next.content.trim() || next.content.startsWith("    ") || next.content.startsWith("\t")) {
          out.push(next.content + next.sep);
          j += 1;
        } else {
          break;
        }
      }
      i = j;
      prevBlank = false;
      continue;
    }

    out.push(repairLineLatexControlChars(content) + sep);
    prevBlank = content.trim().length === 0;
    i += 1;
  }

  return out.join("");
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

const OBVIOUS_CURRENCY_DOLLAR_RE =
  /(^|[^\\$])\$(\d[\d,]*(?:\.\d+)?)(?=[ \t]?(?:美元|美金|元|万|亿|块|\/月|\/年|\/天|\/小时|\/次|\/百万|\/千|(?:USD|CAD|AUD|HKD|SGD|CNY|RMB)\b))/g;

function escapeObviousCurrencyDollars(segment: string): string {
  if (!segment.includes("$")) return segment;
  return segment.replace(
    OBVIOUS_CURRENCY_DOLLAR_RE,
    (_match, lead: string, digits: string) => `${lead}\\$${digits}`,
  );
}

function repairAsymmetricInlineMathDollars(segment: string): string {
  if (!segment.includes("$$")) return segment;

  const mathRuns: Array<{ index: number; len: 1 | 2 }> = [];
  let i = 0;
  while (i < segment.length) {
    if (segment[i] === "\\") {
      i += 2;
      continue;
    }
    if (segment[i] === "$") {
      let run = 0;
      while (i + run < segment.length && segment[i + run] === "$") {
        run += 1;
      }
      if (run === 1 || run === 2) {
        mathRuns.push({ index: i, len: run });
      }
      i += run;
      continue;
    }
    i += 1;
  }

  let ones = 0;
  let twos = 0;
  for (const r of mathRuns) {
    if (r.len === 1) ones += 1;
    else twos += 1;
  }
  if (ones === 0 || twos === 0) return segment;

  const collapseIndices: number[] = [];
  let onesSeen = 0;
  let p = 0;
  while (p < mathRuns.length) {
    if (mathRuns[p].len === 1) {
      onesSeen += 1;
      p += 1;
      continue;
    }
    let q = p;
    while (q < mathRuns.length && mathRuns[q].len === 2) {
      q += 1;
    }
    const groupLen = q - p;
    if (groupLen % 2 === 1) {
      const openParity = (onesSeen + collapseIndices.length) % 2;
      const pick = openParity === 1 ? mathRuns[p] : mathRuns[q - 1];
      collapseIndices.push(pick.index);
    }
    p = q;
  }

  if (collapseIndices.length === 0 || (ones + collapseIndices.length) % 2 !== 0) {
    return segment;
  }

  let out = "";
  let cursor = 0;
  for (const idx of collapseIndices) {
    out += segment.slice(cursor, idx) + "$";
    cursor = idx + 2;
  }
  out += segment.slice(cursor);
  return out;
}

function findFirstUnescapedDollarRunOutsideCode(
  line: string,
): { index: number; len: number } | null {
  let i = 0;
  while (i < line.length) {
    if (line[i] === "`") {
      let ticks = 0;
      while (i + ticks < line.length && line[i + ticks] === "`") {
        ticks += 1;
      }
      const closer = "`".repeat(ticks);
      const closeIdx = line.indexOf(closer, i + ticks);
      if (closeIdx !== -1) {
        i = closeIdx + ticks;
        continue;
      }
      i += ticks;
      continue;
    }
    if (line[i] === "\\") {
      i += 2;
      continue;
    }
    if (line[i] === "$") {
      let run = 0;
      while (i + run < line.length && line[i + run] === "$") {
        run += 1;
      }
      return { index: i, len: run };
    }
    i += 1;
  }
  return null;
}

function countBlockquoteDepth(prefix: string): number {
  let count = 0;
  for (let i = 0; i < prefix.length; i += 1) {
    if (prefix[i] === ">") count += 1;
  }
  return count;
}

function stripLeadingBlockquoteDepth(line: string, depth: number): string | null {
  let rest = line;
  for (let d = 0; d < depth; d += 1) {
    const m = /^[ \t]*>[ \t]?/.exec(rest);
    if (!m) return null;
    rest = rest.slice(m[0].length);
  }
  return rest;
}

function isGfmTableDelimiterLine(unquotedLine: string): boolean {
  const trimmed = unquotedLine.trim();
  if (!trimmed.includes("|") || !trimmed.includes("-")) return false;
  const hasLeadingPipe = trimmed.startsWith("|");
  const hasTrailingPipe = trimmed.endsWith("|") && !trimmed.endsWith("\\|");
  let core = hasLeadingPipe ? trimmed.slice(1) : trimmed;
  if (hasTrailingPipe && core.endsWith("|")) {
    core = core.slice(0, -1);
  }
  const cells = core.split("|").map((c) => c.trim());
  if (cells.length === 0 || cells.some((c) => !/^:?-+:?$/.test(c))) {
    return false;
  }
  if (cells.length === 1) {
    return hasLeadingPipe && hasTrailingPipe && /^:?-{3,}:?$/.test(cells[0]);
  }
  return true;
}

function isDisplayMathHardBoundary(
  lines: string[],
  j: number,
  contPrefix: string,
  bqDepth: number,
): boolean {
  const raw = lines[j];
  if (/^(?:[ \t]*>)+[ \t]*\[![A-Za-z]{2,}\]/.test(raw)) {
    return true;
  }
  const unquoted = stripLeadingBlockquoteDepth(raw, bqDepth);
  if (unquoted === null) {
    return true;
  }
  if (unquoted.trim().length === 0) {
    return true;
  }
  if (parseFenceOpen(unquoted.trimStart()) !== null) {
    return true;
  }
  const afterCont = raw.startsWith(contPrefix) ? raw.slice(contPrefix.length) : unquoted;
  if (/^[ \t]{0,3}#{1,6}(?:[ \t]|$)/.test(afterCont)) {
    return true;
  }
  if (
    /^[ \t]{0,3}(?:-[ \t]*){3,}$|^[ \t]{0,3}(?:\*[ \t]*){3,}$|^[ \t]{0,3}(?:_[ \t]*){3,}$/.test(
      afterCont,
    )
  ) {
    return true;
  }
  if (/^[ \t]{0,3}:::/.test(afterCont)) {
    return true;
  }
  if (unquoted.includes("![") || /<img(?=[\s/>]|$)/i.test(unquoted)) {
    return true;
  }
  if (unquoted.includes("|") && j + 1 < lines.length) {
    const nextUnquoted = stripLeadingBlockquoteDepth(lines[j + 1], bqDepth);
    if (nextUnquoted !== null && isGfmTableDelimiterLine(nextUnquoted)) {
      return true;
    }
  }
  return false;
}

function formatDisplayMathContinuationLine(
  rawMid: string,
  contPrefix: string,
  bqDepth: number,
): string {
  if (contPrefix.length === 0 || rawMid.startsWith(contPrefix)) {
    return rawMid;
  }
  const unquoted = stripLeadingBlockquoteDepth(rawMid, bqDepth) ?? rawMid;
  const trimmed = unquoted.trimStart();
  return trimmed.length > 0 ? `${contPrefix}${trimmed}` : contPrefix.trimEnd();
}

// A prime is punctuation to Markdown. In Q′_3 ... Q'_4, two underscores
// would otherwise turn everything between the variables into emphasis.
const PRIMED_INDEX = /['′″‴]_/;
function protectPrimedIndices(text: string): string {
  if (!PRIMED_INDEX.test(text)) return text;
  return text.replace(/(?<!\\)(\${1,2})(?!\$)[^$\r\n]+?\1(?!\$)|(?<![\w\\@/.:])([A-Za-zα-ωΑ-Ω](?:['′]{1,3}|[″‴]))_(?=[A-Za-zα-ωΑ-Ω0-9{])/g,
    (part, _delimiter, signal: string | undefined) => signal ? signal + "\\_" : part);
}

function normalizeInlineMathLine(line: string, inTable = false): string {
  if (
    !line.includes("\\(") &&
    !line.includes("\\[") &&
    !line.includes("[[cite:") &&
    !PRIMED_INDEX.test(line) &&
    !line.includes("$")
  ) {
    return line;
  }
  return splitInlineCodeSegments(line)
    .map((seg) => {
      if (seg.isCode) return seg.text;
      let s = rescueStandaloneMathCitations(seg.text);
      // GFM splits cells before the citation plugin runs. Protect the pipe
      // while leaving already escaped labels and literal code alone.
      if (inTable) {
        s = s.replace(/(\[\[cite:[^\\|\]\r\n]+)\|/g, "$1\\|");
      }
      // Convert inline `\[ ... \]` on a single line into `$$...$$`
      s = s.replace(/\\\[([^\r\n]+?)\\\]/g, (_m, inner: string) => `$$${inner.trim()}$$`);
      // Convert inline `\( ... \)` into `$...$`
      s = s.replace(/\\\(([^\r\n]+?)\\\)/g, (_m, inner: string) => `$${inner.trim()}$`);
      s = escapeObviousCurrencyDollars(s);
      s = repairAsymmetricInlineMathDollars(s);
      // GFM tokenizes pipes before remark-math receives a table cell.
      if (inTable) {
        s = s.replace(/(?<!\\)(\${1,2})(?!\$)([^$\r\n]+?)\1(?!\$)/g,
          (_m, delimiter: string, formula: string) =>
            delimiter + formula.replace(/(?<!\\)\|/g, "\\vert ") + delimiter);
      }
      return protectPrimedIndices(s);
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
 * - Normalizes non-standalone `$$` display math blocks and bounds unclosed `$$`
 * - Converts LaTeX `\(...\)` and `\[...\]` (including inside blockquotes and lists) to `$...$` / `$$...$$`
 * - Repairs asymmetric single-line inline math (`$ ... $$` / `$$ ... $`)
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
    !normalized.includes("```") &&
    !PRIMED_INDEX.test(normalized) &&
    !normalized.includes("$")
  ) {
    return normalized;
  }

  const lines = normalized.split("\n");
  const out: string[] = [];
  let i = 0;
  let prevBlank = true;
  let inTable = false;

  while (i < lines.length) {
    const line = lines[i];
    const trimmedStart = line.trimStart();
    inTable = line.includes("|") && (
      inTable || isGfmTableDelimiterLine((lines[i + 1] ?? "").replace(/^(?:\s*>\s*)+/, ""))
    );

    // A saved source snapshot quotes escaped Markdown. Its \[label\]\(link\)
    // is literal text, even though both pairs look like TeX delimiters.
    if (/^> \[.+\]\(ks-note-ref:[^)]+\)$/.test(line) && lines[i + 1] === ">" && lines[i + 2]?.startsWith("> ")) {
      out.push(line, lines[i + 1]);
      i += 2;
      while (lines[i]?.startsWith("> ")) out.push(lines[i++]);
      prevBlank = false;
      inTable = false;
      continue;
    }

    // The public card payload is JSON. Normalize math only inside its decoded
    // stem/options so a selected option still matches the persisted string.
    if (line === ":::question" && lines[i + 2] === ":::" && /"cardKey"\s*:/.test(lines[i + 1])) {
      out.push(line, lines[i + 1], lines[i + 2]);
      i += 3;
      prevBlank = false;
      continue;
    }

    // 1. Fenced code block (``` or ~~~)
    const fence = parseFenceOpen(trimmedStart);
    if (fence) {
      inTable = false;
      const bodyLines: string[] = [];
      let j = i + 1;
      let closed = false;
      while (j < lines.length) {
        if (isFenceClose(lines[j].trimStart(), fence.ch, fence.len)) {
          closed = true;
          break;
        }
        bodyLines.push(lines[j]);
        j += 1;
      }

      const firstNonEmpty = bodyLines.find((l) => l.trim().length > 0)?.trim() ?? "";
      if (!fence.info && fence.ch === "`" && MERMAID_FIRST_LINE_RE.test(firstNonEmpty)) {
        const indent = line.slice(0, line.length - trimmedStart.length);
        out.push(`${indent}${"`".repeat(fence.len)}mermaid`);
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

    // 3. Bounded-lookahead `$$` display math normalizer (R8-01 & R8-02)
    const { openPrefix, contPrefix, rest: afterPrefix } = splitMathLinePrefix(line);
    if (afterPrefix.startsWith("$$") && afterPrefix[2] !== "$") {
      const afterOpen = afterPrefix.slice(2);
      const firstRun = findFirstUnescapedDollarRunOutsideCode(afterOpen);

      if (firstRun !== null && firstRun.len === 2) {
        // Case A: Same-line `$$ <inner> $$ [<trailing>]`
        const inner = afterOpen.slice(0, firstRun.index);
        const trailing = afterOpen.slice(firstRun.index + 2);
        if (trailing.trim().length === 0) {
          if (openPrefix === contPrefix && inner.trim().length > 0) {
            out.push(openPrefix + "$$", contPrefix + inner.trim(), contPrefix + "$$");
          } else {
            out.push(`${openPrefix}$$${inner}$$`);
          }
        } else if (inner.trim().length > 0) {
          out.push(`${openPrefix}$$`);
          out.push(`${contPrefix}${inner.trim()}`);
          out.push(`${contPrefix}$$`);
          out.push(`${contPrefix}${normalizeInlineMathLine(trailing.trim())}`);
        } else {
          out.push(normalizeInlineMathLine(line));
        }
        i += 1;
        prevBlank = false;
        continue;
      }

      if (firstRun === null) {
        // Case B: Multi-line `$$` or `$$ <firstLineFormula>` (no `$` on opening line)
        const bqDepth = countBlockquoteDepth(contPrefix);
        let j = i + 1;
        let closed = false;

        while (j < lines.length) {
          if (isDisplayMathHardBoundary(lines, j, contPrefix, bqDepth)) {
            break;
          }
          const hasFullCont = contPrefix.length > 0 && lines[j].startsWith(contPrefix);
          const lineBody = hasFullCont
            ? lines[j].slice(contPrefix.length)
            : (stripLeadingBlockquoteDepth(lines[j], bqDepth) ?? lines[j]).trimStart();
          const candRun = findFirstUnescapedDollarRunOutsideCode(lineBody);
          if (candRun !== null && candRun.len === 2) {
            const beforeClose = hasFullCont
              ? lineBody.slice(0, candRun.index).trimEnd()
              : lineBody.slice(0, candRun.index).trim();
            const afterClose = lineBody.slice(candRun.index + 2).trim();

            out.push(`${openPrefix}$$`);
            if (afterOpen.trim().length > 0) {
              out.push(`${contPrefix}${afterOpen.trim()}`);
            }
            for (let k = i + 1; k < j; k += 1) {
              out.push(formatDisplayMathContinuationLine(lines[k], contPrefix, bqDepth));
            }
            if (beforeClose.trim().length > 0) {
              out.push(`${contPrefix}${beforeClose}`);
            }
            out.push(`${contPrefix}$$`);
            if (afterClose.length > 0) {
              out.push(`${contPrefix}${normalizeInlineMathLine(afterClose)}`);
            }
            i = j + 1;
            prevBlank = false;
            closed = true;
            break;
          }
          j += 1;
        }

        if (closed) {
          continue;
        }

        if (afterOpen.trim().length > 0) {
          out.push(`${openPrefix}\\$\\$${normalizeInlineMathLine(afterOpen)}`);
          i += 1;
          prevBlank = false;
          continue;
        }

        if (j === i + 1) {
          out.push(`${openPrefix}\\$\\$`);
          i += 1;
          prevBlank = false;
          continue;
        }

        out.push(`${openPrefix}$$`);
        for (let k = i + 1; k < j; k += 1) {
          out.push(formatDisplayMathContinuationLine(lines[k], contPrefix, bqDepth));
        }
        out.push(`${contPrefix}$$`);
        i = j;
        prevBlank = false;
        continue;
      }
      // Case C: `afterOpen` has a single `$` (e.g. `$$x = 1$`) -> fall through to `normalizeInlineMathLine`
    }

    // 4. Multi-line `\[ ... \]` display math block (supporting blockquote `> ` and list prefixes)
    if (afterPrefix.startsWith("\\[")) {
      const afterOpen = afterPrefix.slice(2);
      const sameLineClose = afterOpen.indexOf("\\]");
      if (sameLineClose !== -1) {
        const inner = afterOpen.slice(0, sameLineClose).trim();
        const rest = afterOpen.slice(sameLineClose + 2);
        if (rest.trim().length === 0) {
          out.push(`${openPrefix}$$${inner}$$${rest}`);
        } else {
          out.push(`${openPrefix}$$`);
          out.push(`${contPrefix}${inner}`);
          out.push(`${contPrefix}$$`);
          out.push(`${contPrefix}${normalizeInlineMathLine(rest.trim())}`);
        }
        i += 1;
        prevBlank = false;
        continue;
      }

      // Scan ahead for matching `\]`, stopping at fenced code block boundaries
      const bqDepth = countBlockquoteDepth(contPrefix);
      let closeIdx = -1;
      let closePos = -1;
      for (let j = i + 1; j < lines.length; j += 1) {
        const candUnquoted = lines[j].replace(/^[ \t]*(?:>[ \t]?)+/, "").trimStart();
        if (parseFenceOpen(candUnquoted)) {
          break;
        }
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
          out.push(formatDisplayMathContinuationLine(lines[k], contPrefix, bqDepth));
        }
        const closeLine = lines[closeIdx];
        const beforeClose = closeLine.slice(0, closePos);
        const afterClose = closeLine.slice(closePos + 2).trim();
        const strippedBefore = beforeClose.replace(/^[ \t]*(?:>[ \t]?)*/, "").trim();
        if (strippedBefore.length > 0) {
          out.push(`${contPrefix}${strippedBefore}`);
        }
        out.push(`${contPrefix}$$`);
        if (afterClose.length > 0) {
          out.push(`${contPrefix}${normalizeInlineMathLine(afterClose)}`);
        }
        i = closeIdx + 1;
        prevBlank = false;
        continue;
      }
    }

    out.push(normalizeInlineMathLine(line, inTable));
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
