import type {
  PDFDocumentLoadingTask,
  PDFDocumentProxy,
  RenderTask,
} from "pdfjs-dist/legacy/build/pdf.mjs";

type PdfJsModule = typeof import("pdfjs-dist/legacy/build/pdf.mjs");

let cachedPdfJsPromise: Promise<PdfJsModule> | null = null;

export async function getPdfJsModule(): Promise<PdfJsModule> {
  if (!cachedPdfJsPromise) {
    cachedPdfJsPromise = Promise.all([
      import("pdfjs-dist/legacy/build/pdf.mjs"),
      import("pdfjs-dist/legacy/build/pdf.worker.min.mjs?url"),
    ])
      .then(([pdfjsLib, workerMod]) => {
        pdfjsLib.GlobalWorkerOptions.workerSrc = workerMod.default;
        return pdfjsLib;
      })
      .catch((err) => {
        cachedPdfJsPromise = null;
        throw err;
      });
  }
  return cachedPdfJsPromise;
}

export type RawPdfBytes = number[] | Uint8Array | ArrayBuffer;

export function toUint8Array(raw: RawPdfBytes): Uint8Array {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  return new Uint8Array(raw);
}

export interface PdfLoadingHandle {
  promise: Promise<PDFDocumentProxy>;
  destroy: () => Promise<void>;
  opts: { data: Uint8Array };
}

/**
 * Always passes a cloned Uint8Array (`slice()`) to pdf.js so cached buffers
 * are never detached when transferred to the PDF worker thread.
 * Loads `pdfjs-dist` asynchronously on first invocation so it splits out of the main bundle.
 */
export function loadPdfDocument(raw: RawPdfBytes): PdfLoadingHandle {
  const cloned = toUint8Array(raw).slice();
  const opts = { data: cloned };
  let innerTask: PDFDocumentLoadingTask | null = null;
  let destroyed = false;

  const promise = getPdfJsModule().then(async (pdfjsLib) => {
    const task = pdfjsLib.getDocument(opts);
    innerTask = task;
    if (destroyed) {
      await task.destroy();
    }
    return task.promise;
  });

  return {
    promise,
    opts,
    destroy: async () => {
      destroyed = true;
      if (innerTask) {
        await innerTask.destroy();
      }
    },
  };
}

export type PdfDocumentProxy = PDFDocumentProxy;
export type PdfRenderTask = RenderTask;
