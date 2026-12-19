import { api } from "@/lib/ipc";
import {
  cleanupMermaidTempNodes,
  clearMermaidSandboxContainer,
  enqueueMermaidRender,
  getMermaidSandboxContainer,
  nextMermaidRenderId,
} from "@/lib/mermaidRuntime";

const MERMAID_FIRST_LINE_PREFIXES = [
  "flowchart",
  "graph",
  "sequenceDiagram",
  "classDiagram",
  "stateDiagram",
  "erDiagram",
  "mindmap",
  "gantt",
  "pie",
  "gitGraph",
  "timeline",
  "journey",
  "quadrantChart",
  "sankey-beta",
  "xychart-beta",
];

const MAX_RASTER_DIM = 4096;
const MAX_RASTER_PIXELS = 16_000_000;
const IMAGE_LOAD_TIMEOUT_MS = 6000;

export function normalizeMermaidSource(src: string): string {
  return src.replace(/\r\n/g, "\n").trim();
}

function isMermaidFirstLine(trimmed: string): boolean {
  return MERMAID_FIRST_LINE_PREFIXES.some((kw) => {
    if (!trimmed.startsWith(kw)) return false;
    const next = trimmed[kw.length];
    return next === undefined || /\s/.test(next) || next === "-" || next === ":";
  });
}

function parseFenceOpen(trimmedStart: string): { ch: string; len: number; info: string } | null {
  const first = trimmedStart[0];
  if (first !== "`" && first !== "~") return null;
  let len = 0;
  while (len < trimmedStart.length && trimmedStart[len] === first) {
    len += 1;
  }
  if (len < 3) return null;
  const info = trimmedStart.slice(len).trim();
  if (first === "`" && info.includes("`")) return null;
  return { ch: first, len, info };
}

function isFenceClose(trimmedStart: string, fenceCh: string, openLen: number): boolean {
  let len = 0;
  while (len < trimmedStart.length && trimmedStart[len] === fenceCh) {
    len += 1;
  }
  return len >= openLen && trimmedStart.slice(len).trim().length === 0;
}

/**
 * Extract unique normalized Mermaid diagram sources from Markdown text.
 * Matches both explicit ```mermaid fences and bare fences whose first
 * non-empty line is a Mermaid diagram declaration (matching Rust preprocess).
 */
export function extractMermaidBlocks(markdown: string): string[] {
  const normalized = markdown.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");
  const seen = new Set<string>();
  const out: string[] = [];

  let i = 0;
  while (i < lines.length) {
    const trimmedStart = lines[i].trimStart();
    const fence = parseFenceOpen(trimmedStart);
    if (!fence) {
      i += 1;
      continue;
    }
    const bodyLines: string[] = [];
    let j = i + 1;
    while (j < lines.length) {
      if (isFenceClose(lines[j].trimStart(), fence.ch, fence.len)) {
        j += 1;
        break;
      }
      bodyLines.push(lines[j]);
      j += 1;
    }
    i = j;

    const infoLang = (fence.info.split(/\s+/)[0] ?? "").toLowerCase();
    const firstNonEmpty = bodyLines.find((l) => l.trim().length > 0)?.trim() ?? "";
    const isMermaid =
      infoLang === "mermaid" ||
      (infoLang === "" && firstNonEmpty.length > 0 && isMermaidFirstLine(firstNonEmpty));
    if (!isMermaid) continue;

    const key = normalizeMermaidSource(bodyLines.join("\n"));
    if (key.length > 0 && !seen.has(key)) {
      seen.add(key);
      out.push(key);
    }
  }

  return out;
}

function utf8ToBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function parseSvgDimensions(svgEl: SVGSVGElement): { width: number; height: number } {
  const vb = svgEl.getAttribute("viewBox");
  if (vb) {
    const parts = vb
      .trim()
      .split(/[\s,]+/)
      .map(Number);
    if (
      parts.length === 4 &&
      parts[2] > 0 &&
      parts[3] > 0 &&
      Number.isFinite(parts[2]) &&
      Number.isFinite(parts[3])
    ) {
      return { width: Math.ceil(parts[2]), height: Math.ceil(parts[3]) };
    }
  }
  const wAttr = parseFloat(svgEl.getAttribute("width") ?? "");
  const hAttr = parseFloat(svgEl.getAttribute("height") ?? "");
  if (wAttr > 0 && hAttr > 0 && Number.isFinite(wAttr) && Number.isFinite(hAttr)) {
    return { width: Math.ceil(wAttr), height: Math.ceil(hAttr) };
  }
  return { width: 800, height: 600 };
}

function prepareSvgDocument(rawSvg: string): {
  svgText: string;
  width: number;
  height: number;
  hasForeignObject: boolean;
} | null {
  if (typeof DOMParser === "undefined" || typeof XMLSerializer === "undefined") {
    return null;
  }
  const parser = new DOMParser();
  const doc = parser.parseFromString(rawSvg, "image/svg+xml");
  const svgEl = doc.documentElement;
  if (!svgEl || svgEl.tagName.toLowerCase() !== "svg") {
    return null;
  }
  const { width, height } = parseSvgDimensions(svgEl as unknown as SVGSVGElement);
  svgEl.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  svgEl.setAttribute("width", String(width));
  svgEl.setAttribute("height", String(height));
  if (!svgEl.getAttribute("viewBox")) {
    svgEl.setAttribute("viewBox", `0 0 ${width} ${height}`);
  }
  const styleAttr = svgEl.getAttribute("style");
  if (styleAttr) {
    const cleaned = styleAttr.replace(/max-width\s*:\s*[^;]+;?/gi, "").trim();
    if (cleaned) {
      svgEl.setAttribute("style", cleaned);
    } else {
      svgEl.removeAttribute("style");
    }
  }

  const hasForeignObject =
    svgEl.querySelector("foreignObject, foreignobject, script") !== null;
  const serialized = new XMLSerializer().serializeToString(svgEl);
  return { svgText: serialized, width, height, hasForeignObject };
}

async function rasterizeSvgToPng(
  svgText: string,
  width: number,
  height: number,
  preferredScale = 3,
): Promise<string | null> {
  if (typeof document === "undefined" || typeof Image === "undefined") {
    return null;
  }
  let scale = preferredScale;
  const maxDim = Math.max(width, height);
  if (maxDim * scale > MAX_RASTER_DIM) {
    scale = MAX_RASTER_DIM / maxDim;
  }
  if (width * scale * (height * scale) > MAX_RASTER_PIXELS) {
    scale = Math.sqrt(MAX_RASTER_PIXELS / (width * height));
  }
  scale = Math.max(1, scale);

  const outW = Math.max(1, Math.round(width * scale));
  const outH = Math.max(1, Math.round(height * scale));

  const svgDataUri = `data:image/svg+xml;base64,${utf8ToBase64(svgText)}`;

  return new Promise<string | null>((resolve) => {
    const img = new Image();
    const timer = window.setTimeout(() => {
      img.onload = null;
      img.onerror = null;
      resolve(null);
    }, IMAGE_LOAD_TIMEOUT_MS);

    img.onload = () => {
      window.clearTimeout(timer);
      try {
        const canvas = document.createElement("canvas");
        canvas.width = outW;
        canvas.height = outH;
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          resolve(null);
          return;
        }
        ctx.fillStyle = "#ffffff";
        ctx.fillRect(0, 0, outW, outH);
        ctx.drawImage(img, 0, 0, outW, outH);
        const pngDataUri = canvas.toDataURL("image/png");
        if (pngDataUri.startsWith("data:image/png;base64,")) {
          resolve(pngDataUri);
        } else {
          resolve(null);
        }
      } catch {
        resolve(null);
      }
    };
    img.onerror = () => {
      window.clearTimeout(timer);
      resolve(null);
    };
    img.src = svgDataUri;
  });
}

/**
 * Render all unique Mermaid diagrams found across the provided Markdown documents
 * using a minimalist monochrome/slate academic paper theme.
 * Returns a map: normalizedMermaidSource -> data:image/(png|svg+xml);base64,...
 */
export async function renderMermaidDiagramsForExport(
  markdowns: string[],
): Promise<Record<string, string>> {
  const uniqueSources: string[] = [];
  const seen = new Set<string>();
  for (const md of markdowns) {
    for (const block of extractMermaidBlocks(md)) {
      if (!seen.has(block)) {
        seen.add(block);
        uniqueSources.push(block);
      }
    }
  }
  if (uniqueSources.length === 0) {
    return {};
  }

  return enqueueMermaidRender(async () => {
    const results: Record<string, string> = {};
    let mermaid: (typeof import("mermaid"))["default"];
    try {
      const mod = await import("mermaid");
      mermaid = mod.default;
    } catch {
      return results;
    }

    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      htmlLabels: false,
      flowchart: {
        htmlLabels: false,
        useMaxWidth: false,
        curve: "basis",
        padding: 14,
        nodeSpacing: 34,
        rankSpacing: 40,
      },
      class: { htmlLabels: false },
      theme: "base",
      themeVariables: {
        background: "#ffffff",
        primaryColor: "#f8fafc",
        primaryTextColor: "#111827",
        primaryBorderColor: "#334155",
        lineColor: "#475569",
        secondaryColor: "#f1f5f9",
        tertiaryColor: "#ffffff",
        clusterBkg: "#fafafa",
        clusterBorder: "#94a3b8",
        edgeLabelBackground: "#ffffff",
        fontFamily:
          '"Noto Sans SC", "PingFang SC", "Microsoft YaHei", "Segoe UI", sans-serif',
        fontSize: "13px",
      },
    });

    for (const source of uniqueSources) {
      const renderId = nextMermaidRenderId("ks_export_mmd");
      const sandbox = getMermaidSandboxContainer();
      try {
        const rendered = await mermaid.render(renderId, source, sandbox);
        const prepared = prepareSvgDocument(rendered.svg);
        if (!prepared) continue;

        const pngUri = await rasterizeSvgToPng(
          prepared.svgText,
          prepared.width,
          prepared.height,
          3,
        );
        if (pngUri) {
          results[source] = pngUri;
        } else if (!prepared.hasForeignObject) {
          results[source] = `data:image/svg+xml;base64,${utf8ToBase64(prepared.svgText)}`;
        }
      } catch {
        // Gracefully skip broken diagrams; Rust falls back to source listing.
      } finally {
        clearMermaidSandboxContainer();
        cleanupMermaidTempNodes(renderId);
      }
    }

    return results;
  });
}

/**
 * Fetch artifact Markdown payloads and pre-render any Mermaid diagrams for PDF/DOCX export.
 * Never throws: if IPC fetch or Mermaid rendering is unavailable (e.g. unit tests),
 * returns an empty map so export proceeds cleanly.
 */
export async function collectArtifactMermaidImages(
  artifactIds: string[],
): Promise<Record<string, string>> {
  if (artifactIds.length === 0) return {};
  const markdowns: string[] = [];
  for (const id of artifactIds) {
    try {
      const detail = await api.artifactGet(id);
      if (detail && typeof detail.contentMd === "string" && detail.contentMd.length > 0) {
        markdowns.push(detail.contentMd);
      }
    } catch {
      // Ignore fetch error so export still executes
    }
  }
  if (markdowns.length === 0) return {};
  return renderMermaidDiagramsForExport(markdowns);
}
