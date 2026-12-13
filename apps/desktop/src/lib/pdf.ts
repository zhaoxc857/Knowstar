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

export interface PdfUrlLoadOptions {
  url: string;
  disableAutoFetch?: boolean;
  disableStream?: boolean;
  rangeChunkSize?: number;
}

export function toUint8Array(raw: RawPdfBytes): Uint8Array {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  return new Uint8Array(raw);
}

export interface PdfBytesLoadingHandle {
  promise: Promise<PDFDocumentProxy>;
  destroy: () => Promise<void>;
  opts: { data: Uint8Array };
}

export interface PdfUrlLoadingHandle {
  promise: Promise<PDFDocumentProxy>;
  destroy: () => Promise<void>;
  opts: {
    url: string;
    disableAutoFetch: boolean;
    disableStream: boolean;
    rangeChunkSize: number;
  };
}

export type PdfLoadingHandle = PdfBytesLoadingHandle;

function isPdfUrlLoadOptions(
  source: RawPdfBytes | PdfUrlLoadOptions,
): source is PdfUrlLoadOptions {
  return (
    typeof source === "object" &&
    source !== null &&
    !(source instanceof Uint8Array) &&
    !(source instanceof ArrayBuffer) &&
    !Array.isArray(source) &&
    typeof (source as PdfUrlLoadOptions).url === "string"
  );
}

/**
 * Loads a PDF via HTTP 206 byte-range streaming (`ks-material://`) with
 * `disableAutoFetch: true` and `disableStream: false` by default so large
 * PDFs open immediately without downloading the full document up front.
 */
export function loadPdfDocumentFromUrl(
  url: string,
  options?: Omit<PdfUrlLoadOptions, "url">,
): PdfUrlLoadingHandle {
  const opts = {
    url,
    disableAutoFetch: options?.disableAutoFetch ?? true,
    disableStream: options?.disableStream ?? false,
    rangeChunkSize: options?.rangeChunkSize ?? 65536,
  };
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

/**
 * Always passes a cloned Uint8Array (`slice()`) to pdf.js when given raw bytes so cached buffers
 * are never detached when transferred to the PDF worker thread. Also accepts a URL range-streaming
 * descriptor `{ url, disableAutoFetch, disableStream }` for `ks-material://` streaming.
 * Loads `pdfjs-dist` asynchronously on first invocation so it splits out of the main bundle.
 */
export function loadPdfDocument(raw: RawPdfBytes): PdfBytesLoadingHandle;
export function loadPdfDocument(source: PdfUrlLoadOptions): PdfUrlLoadingHandle;
export function loadPdfDocument(
  source: RawPdfBytes | PdfUrlLoadOptions,
): PdfBytesLoadingHandle | PdfUrlLoadingHandle {
  if (isPdfUrlLoadOptions(source)) {
    return loadPdfDocumentFromUrl(source.url, {
      disableAutoFetch: source.disableAutoFetch,
      disableStream: source.disableStream,
      rangeChunkSize: source.rangeChunkSize,
    });
  }

  const cloned = toUint8Array(source).slice();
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
