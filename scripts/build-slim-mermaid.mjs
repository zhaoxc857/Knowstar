#!/usr/bin/env node
/**
 * Deterministic Slim Mermaid Builder for KnowStar (R4)
 *
 * Bundles `mermaid` from `apps/desktop/node_modules/mermaid` via Vite/Rolldown
 * into a single minified IIFE at `apps/desktop/src-tauri/assets/sandbox-libs/mermaid.js`
 * exposing `globalThis.mermaid` / `window.mermaid`.
 *
 * Prunes:
 * - Unused heavy graph layout engines: `elkjs` / `@mermaid-js/layout-elk`,
 *   `cytoscape` / `cytoscape-cose-bilkent` / `cytoscape-fcose`, `swimlanes`, `grid`
 * - Duplicate bundled `katex` inside Mermaid (delegates to `globalThis.katex` when
 *   present, or clean MathML text fallback otherwise)
 * - Exotic diagrams unused by KnowStar (`c4`, `agentflow`, `architecture`, `wardley`,
 *   `ishikawa`, `cynefin`, `venn`, `usecase`, `swimlanes`, `kanban`, `block`, `sankey`,
 *   `ebnf`, `peg`, `abnf`, `railroad`, `packet`, `radar`, `treemap`, `treeView`,
 *   `eventmodeling`, `zenuml`) and their unused `@mermaid-js/parser` Langium grammars.
 *
 * Preserves 100% of KnowStar's 16 academic/dev diagram types and verifies them via jsdom.
 */

import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, "..");
const DESKTOP_DIR = path.join(REPO_ROOT, "apps", "desktop");
const OUTPUT_PATH = path.join(
  DESKTOP_DIR,
  "src-tauri",
  "assets",
  "sandbox-libs",
  "mermaid.js",
);

const MAX_ALLOWED_BYTES = 2 * 1024 * 1024; // Hard ceiling: < 2.0 MiB

/**
 * KnowStar's supported core diagram detector IDs in `mermaid.core.mjs`.
 * (`flowchart-v2` handles both `flowchart` and `graph`; `flowchart-elk` falls back to `dagre`.)
 */
const KEEP_DIAGRAM_IDS = new Set([
  "flowchart-v2",
  "flowchart-elk",
  "sequence",
  "classDiagram",
  "stateDiagram",
  "er",
  "gantt",
  "pie",
  "mindmap",
  "timeline",
  "quadrantChart",
  "gitGraph",
  "requirement",
  "journey",
  "xychart",
  "info",
]);

/**
 * `@mermaid-js/parser` Langium grammar keys required by `KEEP_DIAGRAM_IDS`.
 */
const KEEP_LANGIUM_PARSERS = new Set(["pie", "gitGraph", "info"]);

/**
 * Defense-in-depth filename prefix matcher for exotic diagram chunks.
 */
const PRUNED_DIAGRAM_FILE_PREFIXES = [
  "c4Diagram-",
  "architectureDiagram-",
  "wardleyDiagram-",
  "ishikawaDiagram-",
  "cynefinDiagram-",
  "vennDiagram-",
  "usecaseDiagram-",
  "swimlanesDiagram-",
  "kanban-definition-",
  "blockDiagram-",
  "sankeyDiagram-",
  "ebnfDiagram-",
  "pegDiagram-",
  "abnfDiagram-",
  "railroadDiagram-",
  "zenuml",
];

const VIRTUAL_ENTRY_SPECIFIER = "virtual:ks-slim-mermaid-entry";
const VIRTUAL_ENTRY_ID = "\0ks-slim-mermaid-entry";
const VIRTUAL_KATEX_ID = "\0ks-katex-shim";
const VIRTUAL_ELK_ID = "\0ks-elk-stub";
const VIRTUAL_CYTOSCAPE_ID = "\0ks-cytoscape-stub";
const VIRTUAL_LAYOUT_STUB_ID = "\0ks-layout-stub";
const VIRTUAL_DIAGRAM_PREFIX = "\0ks-pruned-diagram:";

function normalizeSlashes(p) {
  return p.replace(/\\/g, "/");
}

/**
 * Parses `mermaid.core.mjs` to discover exact chunk filenames for all detector IDs,
 * avoiding fragile hardcoded bundler hashes when Mermaid patch versions change.
 */
function discoverPrunedDiagramChunks(mermaidCorePath) {
  const src = fs.readFileSync(mermaidCorePath, "utf8");
  const coreDir = path.dirname(mermaidCorePath);
  const chunkToIds = new Map();

  const detectorRe =
    /var\s+id\w*\s*=\s*"([^"]+)";[\s\S]{0,600}?import\("(\.\/chunks\/mermaid\.core\/[^"]+\.mjs)"\)/g;
  let match;
  while ((match = detectorRe.exec(src)) !== null) {
    const [, diagramId, relChunk] = match;
    const absChunk = normalizeSlashes(path.resolve(coreDir, relChunk));
    const existing = chunkToIds.get(absChunk) ?? [];
    existing.push(diagramId);
    chunkToIds.set(absChunk, existing);
  }

  const prunedChunks = new Map();
  for (const [absChunk, ids] of chunkToIds.entries()) {
    const needed = ids.some((id) => KEEP_DIAGRAM_IDS.has(id));
    if (!needed) {
      prunedChunks.set(absChunk, ids.join(","));
    }
  }
  return prunedChunks;
}

/**
 * Builds a minimal `@mermaid-js/parser` entry keeping only `pie`, `gitGraph`, and `info`
 * so Rolldown/Rollup tree-shakes unused Langium grammar AST tables.
 */
function transformMermaidParserEntry(code, id) {
  const normId = normalizeSlashes(id);
  if (!normId.endsWith("/mermaid-parser.core.mjs") && !normId.endsWith("/mermaid-parser.esm.mjs")) {
    return null;
  }

  const chunkDirMatch = code.match(/\.\/chunks\/mermaid-parser\.[^/]+\//);
  if (!chunkDirMatch) return null;

  const initEntries = [];
  const initRe =
    /(\w+)\s*:\s*(?:\/\*[\s\S]*?\*\/\s*)?(?:__name\()?\s*async\s*\(\)\s*=>\s*\{\s*const\s*\{\s*(\w+)(?:\s*:\s*\w+)?\s*\}\s*=\s*await\s+import\("([^"]+)"\);[\s\S]*?\.(\w+)\.parser\.LangiumParser;/g;
  let match;
  while ((match = initRe.exec(code)) !== null) {
    const [, key, factoryName, importPath, serviceProp] = match;
    if (KEEP_LANGIUM_PARSERS.has(key)) {
      initEntries.push({ key, factoryName, importPath, serviceProp });
    }
  }

  if (initEntries.length !== KEEP_LANGIUM_PARSERS.size) {
    return null;
  }

  const staticImports = initEntries
    .map(
      ({ key, factoryName, importPath }) =>
        `import { ${factoryName} as __create_${key} } from ${JSON.stringify(importPath)};`,
    )
    .join("\n");

  const initializersObj = initEntries
    .map(
      ({ key, serviceProp }) =>
        `  ${JSON.stringify(key)}: () => __create_${key}().${serviceProp}.parser.LangiumParser,`,
    )
    .join("\n");

  return `${staticImports}
const parsers = Object.create(null);
const initializers = {
${initializersObj}
};
function formatLocation(value) {
  return value !== undefined && value >= 0 ? value : "?";
}
export class MermaidParseError extends Error {
  constructor(result) {
    const lexerErrors = result.lexerErrors
      .map((err) => \`Lexer error on line \${formatLocation(err.line)}, column \${formatLocation(err.column)}: \${err.message}\`)
      .join("\\n");
    const parserErrors = result.parserErrors
      .map((err) => \`Parse error on line \${formatLocation(err.token.startLine)}, column \${formatLocation(err.token.startColumn)}: \${err.message}\`)
      .join("\\n");
    super(\`Parsing failed: \${lexerErrors} \${parserErrors}\`);
    this.result = result;
  }
}
export async function parse(diagramType, text) {
  const init = initializers[diagramType];
  if (!init) {
    throw new Error(\`Diagram parser '\${diagramType}' is not bundled in slim Mermaid.\`);
  }
  if (!parsers[diagramType]) {
    parsers[diagramType] = init();
  }
  const result = parsers[diagramType].parse(text);
  if (result.lexerErrors.length > 0 || result.parserErrors.length > 0) {
    throw new MermaidParseError(result);
  }
  return result.value;
}
`;
}

/**
 * Prunes dead VSCode LSP / JSON-RPC CJS wrappers (~7,500 lines) bundled inside
 * `@mermaid-js/parser`'s shared Langium chunk (`chunk-*.mjs`), replacing `require_api2()`
 * with the exact 5 lightweight primitives (`CancellationToken`, `CancellationTokenSource`,
 * `Emitter`, `ResponseError`, `LSPErrorCodes`) actually referenced by Langium's core parser.
 */
function transformMermaidParserSharedChunk(code, id) {
  const normId = normalizeSlashes(id);
  if (
    !normId.includes("/mermaid-parser.core/") ||
    !code.includes("import_vscode_languageserver_protocol") ||
    !code.includes("__toESM(require_api2(), 1)")
  ) {
    return null;
  }

  const lspShimInit = `const __ksLspShim = (() => {
  const noopDispose = { dispose() {} };
  const CancellationToken = {
    None: Object.freeze({ isCancellationRequested: false, onCancellationRequested: () => noopDispose }),
    Cancelled: Object.freeze({ isCancellationRequested: true, onCancellationRequested: (cb) => { cb(); return noopDispose; } }),
    is: (v) => Boolean(v && typeof v.isCancellationRequested === "boolean"),
  };
  class Emitter {
    constructor() { this._ls = []; this.event = (fn) => { this._ls.push(fn); return { dispose: () => { const i = this._ls.indexOf(fn); if (i >= 0) this._ls.splice(i, 1); } }; }; }
    fire(e) { for (const fn of [...this._ls]) fn(e); }
    dispose() { this._ls.length = 0; }
  }
  class CancellationTokenSource {
    constructor() {
      let cancelled = false;
      const em = new Emitter();
      this.token = { get isCancellationRequested() { return cancelled; }, onCancellationRequested: em.event };
      this.cancel = () => { if (!cancelled) { cancelled = true; em.fire(undefined); em.dispose(); } };
      this.dispose = () => { em.dispose(); };
    }
  }
  class ResponseError extends Error {
    constructor(code, message, data) { super(message); this.code = code; this.data = data; }
  }
  const LSPErrorCodes = { RequestCancelled: -32800, ContentModified: -32801, ServerCancelled: -32802, RequestFailed: -32803 };
  return { CancellationToken, CancellationTokenSource, Emitter, ResponseError, LSPErrorCodes };
})();\n`;

  let next = lspShimInit + code;
  next = next.replace(/__toESM\(require_api2\(\),\s*1\)/g, "__ksLspShim");
  next = next.replace(/var\s+(require_[A-Za-z0-9_]+)\s*=\s*__commonJS\(/g, "var $1 = /* @__PURE__ */ __commonJS(");
  return next;
}

/**
 * Rewrites Mermaid's layout loader registry (`chunk-A2MGBORI.mjs` or equivalent)
 * so only `dagre` is registered as default layout engine.
 * Mermaid's built-in `getRegisteredLayoutAlgorithm` then cleanly falls back to `dagre`
 * whenever `stateDiagram-v2` (`elk`) or `mindmap` (`cose-bilkent`) requests an unbundled engine.
 */
function transformLayoutLoaderRegistry(code) {
  if (
    !code.includes("registerDefaultLayoutLoaders") ||
    !code.includes("LAST_RESORT_LAYOUT") ||
    !code.includes("dagre-")
  ) {
    return null;
  }

  const dagreImportMatch = code.match(/import\("(\.\/dagre-[^"]+\.mjs)"\)/);
  if (!dagreImportMatch) return null;
  const dagrePath = dagreImportMatch[1];

  const replaced = code.replace(
    /var\s+registerDefaultLayoutLoaders\s*=[\s\S]*?registerDefaultLayoutLoaders\(\);/,
    `var registerDefaultLayoutLoaders = () => {
  registerLayoutLoaders([
    {
      name: "dagre",
      loader: async () => await import(${JSON.stringify(dagrePath)})
    }
  ]);
};
registerDefaultLayoutLoaders();`,
  );

  return replaced !== code ? replaced : null;
}

function createKnowStarMermaidPrunePlugin(mermaidCorePath) {
  const normMermaidCore = normalizeSlashes(mermaidCorePath);
  const prunedDiagramChunks = discoverPrunedDiagramChunks(mermaidCorePath);

  return {
    name: "knowstar-prune-mermaid",
    enforce: "pre",

    resolveId(source, importer) {
      if (
        source === VIRTUAL_ENTRY_ID ||
        source === VIRTUAL_ENTRY_SPECIFIER ||
        normalizeSlashes(source).endsWith(`/${VIRTUAL_ENTRY_SPECIFIER}`)
      ) {
        return VIRTUAL_ENTRY_ID;
      }
      if (source.startsWith("\0ks-")) return source;

      const cleanSource = source.split("?")[0];

      // 1. Delegate internal KaTeX imports to host globalThis.katex / MathML fallback
      if (
        cleanSource === "katex" ||
        cleanSource.startsWith("katex/") ||
        /\/katex-[A-Z0-9]+\.mjs$/i.test(cleanSource)
      ) {
        return VIRTUAL_KATEX_ID;
      }

      // 2. Prune ELK layout engine (~1.43 MiB)
      if (
        cleanSource === "elkjs" ||
        cleanSource.startsWith("elkjs/") ||
        cleanSource === "@mermaid-js/layout-elk" ||
        cleanSource.startsWith("@mermaid-js/layout-elk/") ||
        /\/elk-[A-Z0-9]+\.mjs$/i.test(cleanSource)
      ) {
        return VIRTUAL_ELK_ID;
      }

      // 3. Prune Cytoscape + cose-bilkent + fcose (~510 KiB)
      if (
        cleanSource === "cytoscape" ||
        cleanSource.startsWith("cytoscape/") ||
        cleanSource === "cytoscape-cose-bilkent" ||
        cleanSource === "cytoscape-fcose" ||
        /\/cose-bilkent-[A-Z0-9]+\.mjs$/i.test(cleanSource)
      ) {
        return VIRTUAL_CYTOSCAPE_ID;
      }

      // 4. Prune optional unused layout chunks (`swimlanes`, `grid`, `d3-sankey`, `zenuml`)
      if (
        cleanSource === "d3-sankey" ||
        cleanSource.startsWith("@mermaid-js/mermaid-zenuml") ||
        /\/(swimlanes|grid)-[A-Z0-9]+\.mjs$/i.test(cleanSource)
      ) {
        return VIRTUAL_LAYOUT_STUB_ID;
      }

      // 5. Resolve relative imports from Mermaid chunks to check against pruned diagrams
      if (importer && !importer.startsWith("\0") && cleanSource.startsWith(".")) {
        const resolved = normalizeSlashes(
          path.resolve(path.dirname(importer.split("?")[0]), cleanSource),
        );
        if (prunedDiagramChunks.has(resolved)) {
          return `${VIRTUAL_DIAGRAM_PREFIX}${prunedDiagramChunks.get(resolved)}`;
        }
        const base = path.basename(resolved);
        if (PRUNED_DIAGRAM_FILE_PREFIXES.some((prefix) => base.startsWith(prefix))) {
          return `${VIRTUAL_DIAGRAM_PREFIX}${base}`;
        }
      }

      return null;
    },

    load(id) {
      if (id === VIRTUAL_ENTRY_ID) {
        return `import mermaid from ${JSON.stringify(normMermaidCore)};
globalThis.mermaid = mermaid;
if (typeof window !== "undefined") {
  window.mermaid = mermaid;
}
export default mermaid;
`;
      }

      if (id === VIRTUAL_KATEX_ID) {
        return `function escapeHtml(value) {
  return String(value)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
const katexShim = {
  renderToString(expr, options) {
    const hostKatex = typeof globalThis !== "undefined" ? globalThis.katex : undefined;
    if (hostKatex && typeof hostKatex.renderToString === "function") {
      try {
        return hostKatex.renderToString(expr, options);
      } catch {
        // Fall back to escaped MathML text below
      }
    }
    return '<math xmlns="http://www.w3.org/1998/Math/MathML"><mtext>' + escapeHtml(expr) + "</mtext></math>";
  }
};
export const renderToString = katexShim.renderToString;
export default katexShim;
`;
      }

      if (id === VIRTUAL_ELK_ID) {
        return `export async function render() {
  throw new Error("ELK layout is not bundled in KnowStar slim Mermaid; use default dagre layout.");
}
export default {};
`;
      }

      if (id === VIRTUAL_CYTOSCAPE_ID) {
        const stub = `function cytoscapeStub() {
  throw new Error("Cytoscape layout is not bundled in KnowStar slim Mermaid.");
}
cytoscapeStub.use = function() {};
export const render = async () => {
  throw new Error("cose-bilkent layout is not bundled in KnowStar slim Mermaid.");
};
export default cytoscapeStub;
`;
        return stub;
      }

      if (id === VIRTUAL_LAYOUT_STUB_ID) {
        return `export const render = async () => {
  throw new Error("Optional layout engine is not bundled in KnowStar slim Mermaid.");
};
export const sankey = () => {
  throw new Error("Sankey diagram is not bundled in KnowStar slim Mermaid.");
};
export const sankeyLinkHorizontal = () => () => "";
export const sankeyLeft = () => 0;
export const sankeyRight = () => 0;
export const sankeyCenter = () => 0;
export const sankeyJustify = () => 0;
export default {};
`;
      }

      if (id.startsWith(VIRTUAL_DIAGRAM_PREFIX)) {
        const label = id.slice(VIRTUAL_DIAGRAM_PREFIX.length);
        return `export const diagram = {
  db: { clear() {} },
  styles: () => "",
  renderer: { draw() {} },
  parser: {
    parse() {
      throw new Error(${JSON.stringify(`Exotic Mermaid diagram '${label}' is excluded from KnowStar slim runtime.`)});
    }
  }
};
export default { diagram };
`;
      }

      return null;
    },

    transform(code, id) {
      const cleanId = id.split("?")[0];
      if (cleanId.startsWith("\0")) return null;

      const parserTransformed = transformMermaidParserEntry(code, cleanId);
      if (parserTransformed) {
        return { code: parserTransformed, map: null, moduleSideEffects: false };
      }

      const parserSharedTransformed = transformMermaidParserSharedChunk(code, cleanId);
      if (parserSharedTransformed) {
        return { code: parserSharedTransformed, map: null, moduleSideEffects: false };
      }

      if (normalizeSlashes(cleanId).includes("/mermaid-parser.core/")) {
        return { code, map: null, moduleSideEffects: false };
      }

      const layoutTransformed = transformLayoutLoaderRegistry(code);
      if (layoutTransformed) {
        return { code: layoutTransformed, map: null };
      }

      return null;
    },
  };
}

/**
 * Installs lightweight deterministic SVG geometry polyfills on a jsdom window
 * so Mermaid's D3/dagre/sequence/gantt/mindmap SVG renderers can compute node bounding boxes.
 */
function installJsdomSvgPolyfills(win) {
  if (!win.matchMedia) {
    win.matchMedia = (query) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => false,
    });
  }

  if (typeof win.CSSStyleSheet !== "undefined") {
    const proto = win.CSSStyleSheet.prototype;
    if (typeof proto.replaceSync !== "function") {
      proto.replaceSync = function () {};
    }
  }

  const measureBox = function () {
    const text = (this?.textContent ?? "").trim();
    const lines = text ? text.split(/\r?\n/) : [""];
    const maxChars = Math.max(1, ...lines.map((l) => l.length));
    const width = Math.max(24, maxChars * 8);
    const height = Math.max(18, lines.length * 18);
    return {
      x: 0,
      y: 0,
      width,
      height,
      top: 0,
      left: 0,
      right: width,
      bottom: height,
      toJSON() {
        return { x: 0, y: 0, width, height };
      },
    };
  };

  for (const ctorName of ["SVGElement", "SVGGraphicsElement", "HTMLElement", "Element"]) {
    const ctor = win[ctorName];
    if (ctor?.prototype) {
      if (typeof ctor.prototype.getBBox !== "function") {
        ctor.prototype.getBBox = measureBox;
      }
      if (typeof ctor.prototype.getComputedTextLength !== "function") {
        ctor.prototype.getComputedTextLength = function () {
          return Math.max(16, ((this?.textContent ?? "").trim().length || 2) * 8);
        };
      }
      if (typeof ctor.prototype.getTotalLength !== "function") {
        ctor.prototype.getTotalLength = () => 100;
      }
      if (typeof ctor.prototype.getPointAtLength !== "function") {
        ctor.prototype.getPointAtLength = (len = 0) => ({ x: len, y: 0 });
      }
    }
  }

  const origGetBoundingClientRect = win.Element.prototype.getBoundingClientRect;
  win.Element.prototype.getBoundingClientRect = function () {
    const rect = origGetBoundingClientRect ? origGetBoundingClientRect.call(this) : null;
    if (rect && (rect.width > 0 || rect.height > 0)) return rect;
    return measureBox.call(this);
  };
}

/**
 * Executes the built single-file `mermaid.js` inside a real jsdom DOM environment
 * and verifies initialization, parsing, and SVG rendering across all 16 core KnowStar diagrams.
 */
export async function verifySlimMermaidBundle(desktopRequire, bundlePath = OUTPUT_PATH) {
  const code = fs.readFileSync(bundlePath, "utf8");
  const byteLen = Buffer.byteLength(code, "utf8");

  if (byteLen >= MAX_ALLOWED_BYTES) {
    throw new Error(
      `Slim Mermaid bundle exceeds 2.0 MiB ceiling: ${byteLen} bytes (${(byteLen / (1024 * 1024)).toFixed(2)} MiB)`,
    );
  }
  if (/<\/script/i.test(code)) {
    throw new Error("Slim Mermaid bundle contains unescaped </script sequence unsafe for inline HTML embedding!");
  }

  const jsdomEntry = desktopRequire.resolve("jsdom");
  const { JSDOM } = await import(pathToFileURL(jsdomEntry).href);
  const dom = new JSDOM("<!doctype html><html><head></head><body><div id=\"sandbox\"></div></body></html>", {
    url: "http://tauri.localhost/",
    pretendToBeVisual: true,
    runScripts: "outside-only",
  });

  const { window: win } = dom;
  // Expose standard Web APIs present in Chromium / WebKit WebViews onto jsdom's VM context
  for (const apiName of [
    "structuredClone",
    "TextEncoder",
    "TextDecoder",
    "URL",
    "URLSearchParams",
    " console",
    "performance",
    " btoa",
    " atob",
    "Intl",
  ]) {
    const key = apiName.trim();
    if (win[key] === undefined && globalThis[key] !== undefined) {
      win[key] = globalThis[key];
    }
  }
  installJsdomSvgPolyfills(win);

  // Polyfill Canvas 2D measureText for diagrams (e.g. xychart / gitGraph / gantt) that measure font metrics
  win.HTMLCanvasElement.prototype.getContext = function () {
    return {
      font: "14px sans-serif",
      measureText: (txt = "") => ({
        width: Math.max(8, String(txt).length * 7.5),
        actualBoundingBoxAscent: 10,
        actualBoundingBoxDescent: 3,
      }),
      fillRect() {},
      clearRect() {},
      beginPath() {},
      arc() {},
      fill() {},
      stroke() {},
      save() {},
      restore() {},
      translate() {},
      scale() {},
    };
  };

  // Evaluate the IIFE inside jsdom's VM context with zero Node/require globals (pure browser sandbox check)
  const vmContext = dom.getInternalVMContext();
  vm.runInContext(code, vmContext, { filename: "mermaid.js" });

  const mermaid = win.mermaid;
  if (!mermaid || typeof mermaid.initialize !== "function" || typeof mermaid.render !== "function") {
    throw new Error("Evaluated mermaid.js did not expose window.mermaid.{initialize,render}");
  }

  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: "default",
    htmlLabels: true,
    flowchart: { htmlLabels: true, useMaxWidth: true },
  });

  const CORE_DIAGRAMS = [
    ["flowchart TD", 'flowchart TD\n  A["Input (x)"] --> B{"Valid?"}\n  B -->|Yes| C["Output"]'],
    ["graph LR", "graph LR\n  Start --> Stop"],
    ["sequenceDiagram", "sequenceDiagram\n  Alice->>Bob: Request\n  Bob-->>Alice: Response"],
    ["classDiagram", "classDiagram\n  class Animal {\n    +String name\n    +speak()\n  }\n  Animal <|-- Dog"],
    ["stateDiagram-v2", "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running : start\n  Running --> [*]"],
    ["stateDiagram (v1)", "stateDiagram\n  [*] --> Active\n  Active --> [*]"],
    ["erDiagram", "erDiagram\n  COURSE ||--o{ MATERIAL : contains\n  COURSE {\n    string id\n    string title\n  }"],
    ["gantt", "gantt\n  title Study Plan\n  dateFormat YYYY-MM-DD\n  section Week 1\n  Review :a1, 2026-01-01, 3d"],
    ["pie", 'pie title Mastery\n  "Mastered" : 75\n  "Learning" : 25'],
    ["mindmap", "mindmap\n  root((Probability))\n    Random Variables\n      Discrete\n      Continuous\n    Limit Theorems"],
    ["timeline", "timeline\n  title Milestones\n  2024 : Foundation\n  2025 : Expansion"],
    [
      "quadrantChart",
      "quadrantChart\n  title Priority Matrix\n  x-axis Low Effort --> High Effort\n  y-axis Low Impact --> High Impact\n  Task A: [0.3, 0.8]",
    ],
    ["gitGraph", "gitGraph\n  commit\n  branch feature\n  checkout feature\n  commit\n  checkout main\n  merge feature"],
    [
      "requirementDiagram",
      "requirementDiagram\n  requirement study_goal {\n    id: 1\n    text: Master linear algebra\n    risk: low\n    verifymethod: test\n  }",
    ],
    [
      "journey",
      "journey\n  title Exam Prep\n  section Read\n    Import PDF: 5: Student\n  section Practice\n    Solve Quiz: 4: Student",
    ],
    [
      "xychart-beta",
      'xychart-beta\n  title "Accuracy"\n  x-axis [W1, W2, W3]\n  y-axis "Score" 0 --> 100\n  bar [65, 80, 92]\n  line [65, 80, 92]',
    ],
    ["flowchart-elk fallback", "flowchart-elk TD\n  X --> Y"],
  ];

  const sandbox = win.document.getElementById("sandbox");
  let idx = 0;
  for (const [label, src] of CORE_DIAGRAMS) {
    idx += 1;
    const parsed = await mermaid.parse(src);
    if (!parsed || !parsed.diagramType) {
      throw new Error(`mermaid.parse failed to detect diagramType for ${label}`);
    }
    const renderId = `ks_verify_${idx}`;
    const rendered = await mermaid.render(renderId, src, sandbox);
    if (!rendered || typeof rendered.svg !== "string" || !rendered.svg.includes("<svg")) {
      throw new Error(`mermaid.render produced invalid SVG for ${label}`);
    }
    sandbox.innerHTML = "";
  }

  // Also test dark/base export theme re-initialization (matching exportMermaid.ts & reader.js)
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    htmlLabels: false,
    flowchart: { htmlLabels: false, useMaxWidth: false },
    theme: "base",
  });
  const exportRendered = await mermaid.render("ks_verify_export", "flowchart LR\n  A --> B", sandbox);
  if (!exportRendered.svg.includes("<svg")) {
    throw new Error("Export theme (htmlLabels: false, theme: base) failed to render SVG");
  }
  sandbox.innerHTML = "";

  // Verify KaTeX math delegation (both without host globalThis.katex and with host globalThis.katex)
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    htmlLabels: true,
    legacyMathML: true,
    flowchart: { htmlLabels: true, useMaxWidth: true },
    theme: "default",
  });
  win.MathMLElement = win.Element;
  const mathFallbackRendered = await mermaid.render(
    "ks_verify_math_fallback",
    'flowchart LR\n  M["$$a^2 + b^2 = c^2$$"]',
    sandbox,
  );
  if (!mathFallbackRendered.svg.includes("<svg")) {
    throw new Error("MathML fallback (without globalThis.katex) failed to render SVG");
  }
  sandbox.innerHTML = "";

  let hostKatexCalled = false;
  win.katex = {
    renderToString(expr) {
      hostKatexCalled = true;
      return `<math xmlns="http://www.w3.org/1998/Math/MathML"><mrow><mi>${expr.slice(0, 1)}</mi></mrow></math>`;
    },
  };
  const mathHostRendered = await mermaid.render(
    "ks_verify_math_host",
    'flowchart LR\n  M["$$x + y$$"]',
    sandbox,
  );
  if (!hostKatexCalled || !mathHostRendered.svg.includes("<svg")) {
    throw new Error("Host globalThis.katex delegation was not invoked during Mermaid math label rendering");
  }
  sandbox.innerHTML = "";

  // Verify pruned exotic diagrams fail cleanly without unhandled TypeError crashes
  let exoticRejected = false;
  try {
    await mermaid.parse("C4Context\n  Person(user, \"User\")");
  } catch {
    exoticRejected = true;
  }
  if (!exoticRejected) {
    throw new Error("Expected pruned exotic diagram C4Context to reject cleanly");
  }

  dom.window.close();
  return { verifiedCount: CORE_DIAGRAMS.length, byteLen };
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const verifyOnly = args.has("--verify-only");
  const skipVerify = args.has("--no-verify");
  const showStats = args.has("--stats");

  const desktopRequire = createRequire(path.join(DESKTOP_DIR, "package.json"));
  const viteEntry = desktopRequire.resolve("vite");
  const { build } = await import(pathToFileURL(viteEntry).href);

  const mermaidCorePath = fs.realpathSync(
    path.join(DESKTOP_DIR, "node_modules", "mermaid", "dist", "mermaid.core.mjs"),
  );

  if (!verifyOnly) {
    const startMs = Date.now();
    const result = await build({
      configFile: false,
      root: DESKTOP_DIR,
      logLevel: "warn",
      plugins: [createKnowStarMermaidPrunePlugin(mermaidCorePath)],
      build: {
        write: false,
        target: ["chrome111", "edge111", "safari16.4"],
        minify: true,
        sourcemap: false,
        emptyOutDir: false,
        lib: {
          entry: VIRTUAL_ENTRY_SPECIFIER,
          name: "mermaid",
          formats: ["iife"],
          fileName: () => "mermaid.js",
        },
        rollupOptions: {
          output: {
            exports: "default",
          },
        },
      },
    });

    const outputs = Array.isArray(result) ? result : [result];
    const chunks = outputs.flatMap((o) => ("output" in o ? o.output : []));
    const jsChunk = chunks.find((c) => c.type === "chunk" && c.isEntry);
    if (!jsChunk || typeof jsChunk.code !== "string") {
      throw new Error("Vite/Rolldown build did not emit an entry IIFE chunk for Mermaid.");
    }

    if (showStats && jsChunk.modules) {
      const topMods = Object.entries(jsChunk.modules)
        .map(([id, info]) => ({
          id: normalizeSlashes(path.relative(DESKTOP_DIR, id.replace(/^\0/, "virtual:"))),
          bytes: info?.renderedLength ?? 0,
        }))
        .sort((a, b) => b.bytes - a.bytes)
        .slice(0, 20);
      console.log("[build-slim-mermaid] Top 20 modules (pre-minify renderedLength):");
      for (const m of topMods) {
        console.log(`  ${String(m.bytes).padStart(9)} B  ${m.id}`);
      }
    }

    // Escape any literal `</script` sequence (case-insensitive) so HTML inlining inside
    // `<script data-ks-lib="mermaid">...</script>` in sandbox.rs & export/html.rs is 100% safe.
    const safeCode = jsChunk.code.replace(/<\/script/gi, "<\\/script");

    fs.mkdirSync(path.dirname(OUTPUT_PATH), { recursive: true });
    fs.writeFileSync(OUTPUT_PATH, safeCode, "utf8");

    const elapsedSec = ((Date.now() - startMs) / 1000).toFixed(2);
    const sizeBytes = Buffer.byteLength(safeCode, "utf8");
    const sizeMiB = (sizeBytes / (1024 * 1024)).toFixed(2);
    console.log(
      `[build-slim-mermaid] Built ${path.relative(REPO_ROOT, OUTPUT_PATH)}: ${sizeBytes.toLocaleString()} bytes (${sizeMiB} MiB) in ${elapsedSec}s`,
    );
  }

  if (!skipVerify) {
    const { verifiedCount, byteLen } = await verifySlimMermaidBundle(desktopRequire, OUTPUT_PATH);
    console.log(
      `[build-slim-mermaid] Verified ${verifiedCount} core diagram types via jsdom against ${(byteLen / (1024 * 1024)).toFixed(2)} MiB single-file IIFE.`,
    );
  }
}

main().catch((err) => {
  console.error("[build-slim-mermaid] FAILED:", err);
  process.exit(1);
});
