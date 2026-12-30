// Both byte-range reads and text selection share one lazy entry and worker URL.
import { GlobalWorkerOptions } from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";

GlobalWorkerOptions.workerSrc = workerUrl;
export { getDocument, TextLayer } from "pdfjs-dist/legacy/build/pdf.mjs";
