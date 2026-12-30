import type { QuickNoteRef, QuickNoteRect } from "@/lib/quickNotesIpc";
import { escapeNoteLabels } from "./noteLinks";

export interface ReaderSource {
  study?: { courseId: string; path: string };
  materialId: string;
  title: string;
  page: number;
  pageCount: number;
  slides: boolean;
  jump: (page: number) => void;
}

function closest(node: Node | null, selector: string) {
  return (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>(selector);
}

function selectedPage(node: Node | null) {
  const el = closest(node, "[data-pdf-text-layer-page],[data-note-page]");
  const page = Number(el?.dataset.pdfTextLayerPage ?? el?.dataset.notePage);
  return Number.isInteger(page) && page > 0 ? page : null;
}

export function selectedPages(selection: Selection) {
  if (!selection.rangeCount) return null;
  const range = selection.getRangeAt(0);
  const pageStart = selectedPage(range.startContainer);
  const pageEnd = selectedPage(range.endContainer);
  return pageStart && pageEnd && pageStart <= pageEnd ? { pageStart, pageEnd } : null;
}

export function selectedAnswer(selection: Selection): QuickNoteRef | null {
  const text = selection.toString().trim();
  if (!text || !selection.rangeCount || text.length > 100000) return null;
  const el = closest(selection.getRangeAt(0).commonAncestorContainer, "[data-quick-note-answer]");
  const { quickNoteAnswer, conversationId, citations } = el?.dataset ?? {};
  if (!quickNoteAnswer || !conversationId) return null;
  return {
    id: crypto.randomUUID(), kind: "tutor", quoteSnapshot: text, messageId: quickNoteAnswer, conversationId,
    citationsJson: citations && new Blob([citations]).size <= 65536 ? citations : undefined,
  };
}

export function referenceMarkdown(ref: QuickNoteRef, label: string) {
  const link = `[${label}](ks-note-ref:${ref.id})`;
  if (ref.kind === "page") return link;
  if (ref.kind === "image") return `\n\n!${link}\n\n`;
  // Quote literal text, including newlines. Raw Markdown and formula delimiters are inert here.
  const text = (ref.quoteSnapshot ?? "").replace(/\r\n?/g, "\n")
    .replace(/[\\`*_{}[\]()#+.:!|<>~$&=-]/g, "\\$&").replaceAll("\n", "\n> ");
  return `\n\n> ${link}\n>\n> ${escapeNoteLabels(text)}\n\n`;
}

export function cropPage(source: HTMLCanvasElement | HTMLImageElement, rect: QuickNoteRect) {
  const width = source instanceof HTMLCanvasElement ? source.width : source.naturalWidth;
  const height = source instanceof HTMLCanvasElement ? source.height : source.naturalHeight;
  const w = Math.round(width * rect.width), h = Math.round(height * rect.height);
  if (!width || !height || w < 3 || h < 3 || w > 8192 || h > 8192 || w * h > 16777216 ||
      rect.x < 0 || rect.y < 0 || rect.x + rect.width > 1.00001 || rect.y + rect.height > 1.00001) {
    throw new RangeError();
  }
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error();
  ctx.drawImage(source, rect.x * width, rect.y * height, w, h, 0, 0, w, h);
  const png = canvas.toDataURL("image/png").split(",")[1];
  if (!png || png.length > Math.ceil(5 * 1024 * 1024 / 3) * 4) throw new RangeError();
  return png;
}
