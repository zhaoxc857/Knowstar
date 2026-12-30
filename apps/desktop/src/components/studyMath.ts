import type { ExtraProps } from "react-markdown";
import type rehypeKatex from "rehype-katex";
import katex from "katex";

type Element = NonNullable<ExtraProps["node"]>;
type Child = Element["children"][number];

export const mathOptions = { trust: false, strict: false, throwOnError: false, maxSize: 20 } as const;

const SCRIPT = /[_^²³¹⁰⁴-⁹⁺⁻⁼⁽⁾ⁿⁱ₀-₉₊-₎ₐ-ₜᵢⱼᵣᵤᵥ]/;
export const mayContainMath = (s: string) => SCRIPT.test(s) || /[$\\]|<(?:su[bp]|u|br *\/?)>/i.test(s);

// Some PowerPoint PDF bookmarks contain spoken font descriptions instead of
// the signal name. Only recognize a slide heading or its saved reader badge.
// Keep selections on subsequent lines, ordinary prose, code and filenames literal.
export function slideBookmark(text: string, asMath = true): string {
  if (!text.includes("加粗斜体")) return text;
  const heading = /^(?:(?:第 \d+ 页|p\. \d+) · )?幻灯片[ \t]*\d+[：:][^\r\n]*/.exec(text)?.[0];
  if (!heading || /[`$\\[\]<>]/.test(heading)) return text;
  const letters = /(?:加粗斜体[ \t]+(?:大写[ \t]+[A-Z]|小写[ \t]+[a-z])(?![A-Za-z0-9_])(?:[ \t]+(?=加粗斜体))?)+/g;
  const title = heading.replace(letters, run => {
    const name = run.replace(/[^A-Za-z]/g, "");
    return asMath ? "$\\boldsymbol{" + name + "}$" : name;
  });
  return title + text.slice(heading.length);
}

// Match isolated variables, not words, identifiers or compact HDL expressions such
// as A^B. Explicit math is already a code node by this point and never reaches here.
const START = /(?<![a-zA-Z0-9_\\@])(?:\\[a-zA-Z]+|[0-9]*(?:cp|[a-z]?[A-Z]{1,6}|[a-zα-ωΑ-Ω])|[0-9]+)(?![a-zA-Z0-9])/g;
const SYMBOL = /^\\(?:alpha|beta|gamma|delta|epsilon|varepsilon|zeta|eta|theta|vartheta|iota|kappa|lambda|mu|nu|xi|pi|rho|sigma|tau|upsilon|phi|varphi|chi|psi|omega|Gamma|Delta|Theta|Lambda|Xi|Pi|Sigma|Upsilon|Phi|Psi|Omega|infty|cdot|times|pm|leq?|geq?|neq|approx|to|Rightarrow|land|lor|neg|oplus|otimes|forall|exists|partial|nabla|sum|prod|int)$/;
const ACCENT = /^\\(?:overline|underline|sqrt|bar|hat|vec|dot|ddot|tilde|mathrm|mathbf|mathbb|mathcal)$/;
const FRACTION = /^\\[td]?frac$/;
const UNICODE_SCRIPT = /^[²³¹⁰⁴-⁹⁺⁻⁼⁽⁾ⁿⁱ₀-₉₊-₎ₐ-ₜᵢⱼᵣᵤᵥ]+/;

// Only attempt a short, balanced group. Leave incomplete input alone while streaming.
function groupEnd(s: string, offset: number): number {
  if (s[offset] !== "{") return -1;
  let depth = 0;
  for (let i = offset; i < Math.min(offset + 256, s.length); i++) {
    if (s[i] === "\n") break;
    if (s[i] === "\\") i++;
    else if (s[i] === "{") depth++;
    else if (s[i] === "}" && --depth === 0) return i + 1;
  }
  return -1;
}

function atomEnd(s: string, start: number, base: string): number {
  let end = start + base.length;
  if (base.startsWith("\\")) {
    if (FRACTION.test(base) || ACCENT.test(base)) {
      end = groupEnd(s, end);
      if (end === -1) return -1;
      if (FRACTION.test(base)) end = groupEnd(s, end);
      if (end === -1) return -1;
    } else if (!SYMBOL.test(base) && base !== "\\lvert" && base !== "\\rvert") return -1;
  } else if (base.length > 1 && !/^\d+$/.test(base) && !/^(?:[_^]\{|\\overline\{)/.test(s.slice(end, end + 12))) {
    // Require explicit grouping for multi-letter pins, to leave names and HDL alone.
    if (s[start - 1] !== "}") return -1;
  } else if (/^[A-Z]$/.test(base) && s.startsWith("/\\overline{", end)) {
    end = groupEnd(s, end + "/\\overline".length);
    if (end === -1) return -1;
  }
  if (/^[A-Za-zα-ωΑ-Ω]$/.test(base)) {
    end += /^(?:['′]{1,3}|[″‴])(?=_)/.exec(s.slice(end, end + 4))?.[0].length ?? 0;
  }
  for (let i = 0; i < 2; i++) {
    const kind = s[end];
    if (kind !== "^" && kind !== "_") break;
    if (s[++end] === "{") {
      end = groupEnd(s, end);
      if (end === -1) return -1;
    } else {
      const next = s.slice(end, end + 10);
      const part = (kind === "_" ? /^(?:[A-Z]{1,4}(?:max|min|\d{0,2})|\d{1,4}|in|out|max|min|[a-zα-ω])/ : /^(?:-?\d{1,4}|[ijkmn])/).exec(next);
      if (!part) return -1;
      end += part[0].length;
    }
  }
  end += UNICODE_SCRIPT.exec(s.slice(end, end + 24))?.[0].length ?? 0;
  return end;
}

// Adjacent factors on a slide can be separate PDF runs. Keep a term such as
// A\overline{B} or \overline{D}Q^{n} in one math box, with no text gaps.
function notationEnd(s: string, start: number, base: string): number {
  if (s[start - 1] === "/" && !/[0-9})]/.test(s[start - 2] ?? "")) return -1;
  if (s[start - 1] === "." && !/^\d/.test(base)) return -1;
  let end = atomEnd(s, start, base);
  if (end < 0) return -1;
  let math = base.startsWith("\\") || end > start + base.length;
  const adjacent = /^(?:\\[a-zA-Z]+|[A-Z]{1,8}|[a-z])(?![a-zA-Z0-9])/;
  for (let i = 0; i < 16 && end - start < 256; i++) {
    const next = adjacent.exec(s.slice(end, end + 32))?.[0];
    if (!next || (!math && !next.startsWith("\\"))) break;
    const tail = atomEnd(s, end, next);
    if (tail === -1) break;
    math = true;
    end = tail;
  }
  if (!math || /^[a-zA-Z0-9_^]|^\.[a-zA-Z0-9]/.test(s.slice(end, end + 2))) return -1;
  if (base === "\\lvert" && !s.slice(start, end).endsWith("\\rvert")) return -1;
  return end;
}

// A prime already occupies the superscript slot. Group the base before
// attaching a second exponent, preserving unprimed terms in the same expression.
function primeBase(tex: string): string {
  if (!/['′″‴]_/.test(tex)) return tex;
  return tex.replace(/(?<![\\A-Za-z])([A-Za-zα-ωΑ-Ω])(['′]{1,3}|[″‴])(?=_(?:\{[^{}\r\n]{1,64}\}|[0-9]{1,4}|[A-Za-zα-ωΑ-Ω])(\^)?)/g,
    (_match, letter: string, primes: string, power: string | undefined) => {
      const count = primes === "″" ? 2 : primes === "‴" ? 3 : primes.length;
      const base = letter + "'".repeat(count);
      return power ? "{" + base + "}" : base;
    });
}

// Raw notes and model replies sometimes omit the braces on a port or
// multi-digit index. Keep products like x_iy_i and explicit groups intact.
export function groupedScripts(tex: string): string {
  return primeBase(tex)
    .replace(/(?<!\\)_([A-Z]{1,4}(?:max|min)|[A-Z]{2,4}\d{0,2}|in|out|min|max|\d{2,})(?![a-zA-Z0-9])/g, "_{$1}")
    .replace(/(?<!\\)\^(-\d+|\d{2,})(?![a-zA-Z0-9])/g, "^{$1}");
}

// Failed guesses stay readable instead of rendering a KaTeX error.
function validInferredMath(tex: string): boolean {
  try {
    katex.renderToString(tex, { ...mathOptions, throwOnError: true, output: "mathml" });
    return true;
  } catch { return false; }
}

// While typing, only take a complete, single indexed variable. Avoid links,
// identifiers, complex TeX and partially written expressions in the editor.
export function bareScriptEnd(text: string, at: number): number {
  const base = text[at];
  if (!/^[A-Za-zα-ωΑ-Ω]$/.test(base) || /[a-zA-Z0-9_@/.:\\]/.test(text[at - 1] ?? "")) return -1;
  const next = text[at + 1] ?? "";
  if (!/['′″‴]/.test(next) && !SCRIPT.test(next)) return -1;
  const end = notationEnd(text, at, base);
  if (end < 0 || end - at > 96) return -1;
  const token = text.slice(at, end);
  if (token.includes("{}") || /[\\`$*[\]<>%#&]/.test(token)) return -1;
  return validInferredMath(groupedScripts(token)) ? end : -1;
}

function textMath(node: Extract<Child, { type: "text" }>): Child[] {
  const s = node.value;
  if (!mayContainMath(s)) return [node];
  const out: Child[] = [];
  let consumed = 0;
  for (const match of s.matchAll(START)) {
    if (match.index < consumed) continue;
    const end = notationEnd(s, match.index, match[0]);
    if (end < 0) continue;
    const tex = groupedScripts(s.slice(match.index, end));
    if (!validInferredMath(tex)) continue;
    if (consumed < match.index) out.push({ type: "text", value: s.slice(consumed, match.index) });
    out.push({
      type: "element", tagName: "code", properties: { className: ["language-math", "math-inline"] },
      children: [{ type: "text", value: tex }],
    });
    consumed = end;
  }
  if (!consumed) return [node];
  if (consumed < s.length) out.push({ type: "text", value: s.slice(consumed) });
  return out;
}

// KaTeX lacks TeX's array intercolumn spacing and partial rules. Preserve the
// alignment, vertical separators and every cell. Only the display copy loses
// those layout hints. The PDF compiler still receives the original formula.
export function displayMathSource(source: string): string {
  let tex = primeBase(source);
  // The slide uses adjacent colored groups to line up digits. A bare
  // \color declaration would also tint the following bases and operators.
  if (tex.includes("\\color{")) {
    tex = tex.replace(/\\\\|\\color(\{[a-zA-Z]+\})(?=\{)/g,
      (token, name: string | undefined) => name ? "\\textcolor" + name : token);
  }
  if (!tex.includes("\\begin{array}")) return tex;
  tex = tex
    .replace(/\\begin\{array\}\{((?:[clr| ]|@\{(?:\\q?quad)?\}){1,64})\}/g,
      (_, spec: string) => "\\begin{array}{" + spec.replace(/@\{(?:\\q?quad)?\}/g, "") + "}")
    .replace(/\\cline\{[1-9]\d?-[1-9]\d?\}/g, " ");
  return tex;
}

function adaptStudyFormula(node: Element) {
  const classes = node.properties.className;
  if (!Array.isArray(classes) || !classes.some((name) =>
    name === "math-inline" || name === "math-display" || name === "language-math",
  )) return;
  const value = node.children[0];
  if (node.children.length !== 1 || value?.type !== "text") return;
  value.value = displayMathSource(value.value);
}

// Runs after directives and citations, before KaTeX. No rewriting of stored
// answers, note source, link targets, HTML attributes, or executable code.
export function rehypeStudyMath(): ReturnType<typeof rehypeKatex> {
  return (tree) => {
    function visit(node: Child): Child[] {
      if (node.type === "text") return textMath(node);
      if (node.type !== "element" || ["a", "cite", "img", "input"].includes(node.tagName)) return [node];
      // Markdown has already unescaped captured text. Do not reinterpret a
      // reference's literal payload as bare scripts or formatting tags.
      if (node.tagName === "blockquote" && node.children.some(p =>
        p.type === "element" && p.tagName === "p" && p.children.some(a =>
          a.type === "element" && a.tagName === "a" && String(a.properties.href).startsWith("ks-note-ref:"),
        ),
      )) return [node];
      if (node.tagName === "code") {
        adaptStudyFormula(node);
        return [node];
      }
      if (node.tagName === "pre") {
        const code = node.children[0];
        if (code?.type === "element" && code.tagName === "code") adaptStudyFormula(code);
        return [node];
      }
      const next: Child[] = [];
      const children = node.children;
      for (let i = 0; i < children.length; i++) {
        const child = children[i];
        // Attribute-free OCR marks only. Do not enable raw HTML.
        if (child.type === "raw") {
          if (/^<br *\/?>$/i.test(child.value)) {
            next.push({ type: "element", tagName: "br", properties: {}, children: [] });
            continue;
          }
          const tag = /^<(sup|sub|u)>$/i.exec(child.value)?.[1]?.toLowerCase();
          const body = children[i + 1], close = children[i + 2];
          if (tag && body?.type === "text" && close?.type === "raw" && close.value.toLowerCase() === `</${tag}>`) {
            next.push({ type: "element", tagName: tag, properties: {}, children: [body] });
            i += 2;
            continue;
          }
        }
        next.push(...visit(child));
      }
      node.children = next;
      return [node];
    }
    for (const child of tree.children) if (child.type === "element") visit(child);
  };
}
