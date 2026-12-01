import * as pdfjsLib from "pdfjs-dist/legacy/build/pdf.mjs";
import pdfWorkerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";

pdfjsLib.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

export type RawPdfBytes = number[] | Uint8Array | ArrayBuffer;

export function toUint8Array(raw: RawPdfBytes): Uint8Array {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  return new Uint8Array(raw);
}

/**
 * Always passes a cloned Uint8Array (`slice()`) to pdf.js so cached buffers
 * are never detached when transferred to the PDF worker thread.
 */
export function loadPdfDocument(raw: RawPdfBytes) {
  const bytes = toUint8Array(raw);
  return pdfjsLib.getDocument({ data: bytes.slice() });
}

export type PdfDocumentProxy = pdfjsLib.PDFDocumentProxy;
export type PdfRenderTask = pdfjsLib.RenderTask;
