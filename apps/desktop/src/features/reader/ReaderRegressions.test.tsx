import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { PaperNoteView, PaperView, SectionNode, SlideImage } from "@/lib/ipc";
import type { MaterialAnnotation } from "@/lib/materialAnnotationsIpc";
import { loadPdfDocument } from "@/lib/pdf";
import { renderWithProviders } from "@/test/testUtils";
import { PaperNotesPanel } from "./PaperNotesPanel";
import {
  PdfViewer,
  type PdfCitationHighlight,
  type PdfHighlightCreatePayload,
} from "./PdfViewer";
import { SlideViewer } from "./SlideViewer";
import { TextReader } from "./TextReader";

const textLayerHooks = {
  onRender: null as ((pageNumber: number, container: HTMLElement) => Promise<void> | void) | null,
  onCancel: null as ((pageNumber: number, container: HTMLElement) => void) | null,
};

vi.mock("pdfjs-dist/legacy/build/pdf.mjs", () => ({
  TextLayer: class MockTextLayer {
    private readonly container: HTMLElement;
    private readonly pageNumber: number;
    private readonly items: Array<{ str?: string }>;
    private cancelled = false;

    constructor({
      textContentSource,
      container,
    }: {
      textContentSource?: { items?: Array<{ str?: string }> };
      container: HTMLElement;
      viewport: unknown;
    }) {
      this.container = container;
      this.pageNumber = Number.parseInt(
        container.getAttribute("data-pdf-text-layer-page") ?? "0",
        10,
      );
      this.items = Array.isArray(textContentSource?.items) ? textContentSource.items : [];
    }

    async render(): Promise<void> {
      if (this.cancelled) return;
      for (const item of this.items) {
        if (typeof item?.str === "string" && item.str.length > 0) {
          const span = document.createElement("span");
          span.textContent = item.str;
          this.container.appendChild(span);
        }
      }
      await textLayerHooks.onRender?.(this.pageNumber, this.container);
    }

    cancel(): void {
      this.cancelled = true;
      textLayerHooks.onCancel?.(this.pageNumber, this.container);
    }
  },
}));

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: vi.fn(),
}));

describe("W2-S8 Reader Viewers & PaperNotesPanel Regressions", () => {
  const originalIntersectionObserver = globalThis.IntersectionObserver;

  afterEach(async () => {
    textLayerHooks.onRender = null;
    textLayerHooks.onCancel = null;
    cleanup();
    clearMocks();
    vi.clearAllMocks();
    globalThis.IntersectionObserver = originalIntersectionObserver;
    await i18n.changeLanguage("en-US");
  });

  it("SlideViewer lazily loads off-screen slide thumbnails via IntersectionObserver instead of firing all IPCs on mount", async () => {
    const observedElements = new Map<Element, IntersectionObserverCallback>();

    class MockIntersectionObserver implements IntersectionObserver {
      readonly root: Element | Document | null = null;
      readonly rootMargin = "160px";
      readonly scrollMargin = "0px";
      readonly thresholds = [0];
      private readonly cb: IntersectionObserverCallback;

      constructor(cb: IntersectionObserverCallback) {
        this.cb = cb;
      }
      observe(target: Element) {
        observedElements.set(target, this.cb);
      }
      unobserve(target: Element) {
        observedElements.delete(target);
      }
      disconnect() {
        for (const [el, cb] of observedElements.entries()) {
          if (cb === this.cb) observedElements.delete(el);
        }
      }
      takeRecords(): IntersectionObserverEntry[] {
        return [];
      }
    }

    globalThis.IntersectionObserver =
      MockIntersectionObserver as unknown as typeof IntersectionObserver;

    const requestedPages: number[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "material_read_slide_image") {
        const { page } = args as { page: number };
        requestedPages.push(page);
        return `data:image/png;base64,SLIDE_${page}`;
      }
      return undefined;
    });

    const slides: SlideImage[] = Array.from({ length: 12 }, (_, idx) => ({
      page: idx + 1,
      imagePath: `s_${idx + 1}.png`,
      notes: `Notes ${idx + 1}`,
    }));

    renderWithProviders(
      <SlideViewer materialId="mat_slides_12" slides={slides} page={1} onPageChange={vi.fn()} />,
    );

    await screen.findByTestId("slide-main-image");
    // Only active slide 1 was requested on mount (eliminates 12-way Base64 IPC storm)
    expect(requestedPages).toEqual([1]);

    // Simulate thumbnail 5 scrolling into view
    const thumb5 = screen.getByTestId("slide-thumb-5");
    const cb5 = observedElements.get(thumb5);
    expect(cb5).toBeDefined();
    act(() => {
      cb5!(
        [
          {
            isIntersecting: true,
            intersectionRatio: 1,
            target: thumb5,
          } as unknown as IntersectionObserverEntry,
        ],
        {} as IntersectionObserver,
      );
    });

    await waitFor(() => expect(requestedPages).toContain(5));
    expect(requestedPages).toEqual([1, 5]);
  });

  it("TextReader keeps heading DOM nodes mounted across state changes, escapes CSS selector attributes, and avoids scrolling to bottom on unmatched sections", () => {
    const scrollSpy = vi.fn();
    Element.prototype.scrollIntoView = scrollSpy;

    const sections: SectionNode[] = [
      {
        id: 'sec:"quoted"-1',
        materialId: "m1",
        parentId: null,
        ord: 0,
        level: 1,
        title: "Introduction",
        pageStart: 1,
        pageEnd: 1,
      },
      {
        id: "sec:2",
        materialId: "m1",
        parentId: null,
        ord: 1,
        level: 1,
        title: "Methods",
        pageStart: 2,
        pageEnd: 2,
      },
      {
        id: "sec:unmatched",
        materialId: "m1",
        parentId: null,
        ord: 2,
        level: 1,
        title: "Unmatched Appendix Heading",
        pageStart: 99,
        pageEnd: 99,
      },
    ];

    const md = "# Introduction\n\nIntro paragraph.\n\n# Methods\n\nMethods paragraph.";

    const { rerender } = renderWithProviders(
      <TextReader
        kind="md"
        textContent={md}
        sections={sections}
        currentPage={1}
        activeSectionId='sec:"quoted"-1'
        scrollNonce={1}
      />,
    );

    const reader = screen.getByTestId("text-reader");
    const h1Before = reader.querySelector("h1")!;
    expect(h1Before).toHaveTextContent("Introduction");
    expect(scrollSpy).toHaveBeenCalledTimes(1);

    // Switching active section updates highlight without unmounting/recreating heading DOM nodes
    scrollSpy.mockClear();
    rerender(
      <TextReader
        kind="md"
        textContent={md}
        sections={sections}
        currentPage={2}
        activeSectionId="sec:2"
        scrollNonce={2}
      />,
    );

    const h1After = reader.querySelector("h1")!;
    expect(h1After).toBe(h1Before);
    expect(scrollSpy).toHaveBeenCalledTimes(1);

    // Unmatched section must NOT match a hidden bottom .sr-only span or scroll to bottom
    scrollSpy.mockClear();
    expect(reader.querySelector(".sr-only")).toBeNull();
    rerender(
      <TextReader
        kind="md"
        textContent={md}
        sections={sections}
        currentPage={99}
        activeSectionId="sec:unmatched"
        scrollNonce={3}
      />,
    );
    expect(scrollSpy).not.toHaveBeenCalled();
  });

  it("PdfViewer supports Left/Right arrow page shortcuts (ignoring input focus) and clears stale text layer on render error", async () => {
    await i18n.changeLanguage("en-US");

    let shouldFailPage = false;
    vi.mocked(loadPdfDocument).mockImplementation(
      () =>
        ({
          promise: Promise.resolve({
            numPages: 5,
            getPage: vi.fn(async (num: number) => {
              if (shouldFailPage && num === 3) {
                throw new Error("Corrupted page stream");
              }
              return {
                pageNumber: num,
                getViewport: ({ scale }: { scale: number }) => ({
                  width: 600 * scale,
                  height: 800 * scale,
                }),
                render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
              };
            }),
            cleanup: vi.fn(async () => {}),
          }),
          destroy: vi.fn(async () => {}),
        }) as unknown as ReturnType<typeof loadPdfDocument>,
    );

    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      return undefined;
    });

    const onPageChange = vi.fn();
    const { rerender } = renderWithProviders(
      <PdfViewer materialId="m_pdf_reg" page={2} totalPages={5} onPageChange={onPageChange} />,
    );

    await screen.findByTestId("pdf-canvas");

    // ArrowRight / ArrowLeft navigate pages when focus is outside input
    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(onPageChange).toHaveBeenCalledWith(3);
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    expect(onPageChange).toHaveBeenCalledWith(1);

    // Arrow key inside page number input must NOT trigger page jump
    onPageChange.mockClear();
    const pageInput = screen.getByRole("spinbutton");
    fireEvent.keyDown(pageInput, { key: "ArrowRight" });
    expect(onPageChange).not.toHaveBeenCalled();

    // Inject a fake leftover span into text layer, then trigger a render error on page 3 -> text layer is cleared
    const textLayer = screen.getByTestId("pdf-text-layer");
    const staleSpan = document.createElement("span");
    staleSpan.textContent = "Stale previous page text";
    textLayer.appendChild(staleSpan);
    expect(textLayer.childNodes.length).toBe(1);

    shouldFailPage = true;
    rerender(
      <PdfViewer materialId="m_pdf_reg" page={3} totalPages={5} onPageChange={onPageChange} />,
    );

    await waitFor(() => expect(textLayer.childNodes.length).toBe(0));
    expect(await screen.findByText(/Corrupted page stream/)).toBeInTheDocument();
  });

  it("PaperNotesPanel renders KaTeX formulas via DocRenderer, shows all 8 TL;DR fields, and keeps Export enabled when total notes > 0", async () => {
    await i18n.changeLanguage("en-US");

    const paper: PaperView = {
      id: "paper_notes_reg",
      title: "Attention Notes Test",
      authors: ["Alice"],
      abstractText: null,
      year: 2025,
      venue: "ICLR",
      doi: null,
      arxivId: null,
      openalexId: null,
      s2Id: null,
      url: null,
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 10,
      referenceCount: 5,
      bibtexRaw: null,
      materialId: "mat_notes_1",
      materialParseStatus: "ready",
      readStatus: "reading",
      rating: 4,
      tags: [],
      tldrJson: JSON.stringify({
        researchQuestion: "RQ-Text",
        coreHypothesis: "Hypothesis-Text",
        methodology: "Method-Text",
        datasetsAndBaselines: ["LongBench-v2"],
        keyFindings: ["F1", "F2", "F3", "F4-Unclipped"],
        novelty: ["Novel-Kernel"],
        limitations: ["Hopper-Only"],
        codeAndDataLinks: ["https://example.org/repo"],
        generatedAt: 1700000000000,
      }),
      reproChecklistJson: null,
      sourceProvider: "arxiv",
      projectIds: [],
      noteCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    const notes: PaperNoteView[] = [
      {
        id: "n_eq_1",
        paperId: paper.id,
        pageNumber: 4,
        quoteText: null,
        contentMd: "Energy formula $E = mc^2$ verified.",
        noteKind: "equation",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "research_note_list") return notes;
      return undefined;
    });

    renderWithProviders(
      <PaperNotesPanel paper={paper} currentPage={1} onJumpToPage={vi.fn()} />,
    );

    // All 8 TL;DR fields (including 4th finding, coreHypothesis, novelty, limitations, links) are displayed
    const tldrCard = await screen.findByTestId("paper-notes-tldr-card");
    expect(tldrCard).toHaveTextContent("RQ-Text");
    expect(tldrCard).toHaveTextContent("Hypothesis-Text");
    expect(tldrCard).toHaveTextContent("Method-Text");
    expect(tldrCard).toHaveTextContent("LongBench-v2");
    expect(tldrCard).toHaveTextContent("F4-Unclipped");
    expect(tldrCard).toHaveTextContent("Novel-Kernel");
    expect(tldrCard).toHaveTextContent("Hopper-Only");
    expect(tldrCard).toHaveTextContent("https://example.org/repo");

    // Note body renders KaTeX via DocRenderer
    const noteBody = await screen.findByTestId("paper-note-body-n_eq_1");
    expect(noteBody.querySelector(".katex")).not.toBeNull();

    // Filtering to an empty kind ("todo") or non-matching search query keeps Export enabled because totalNotesCount === 1
    fireEvent.click(screen.getByTestId("paper-notes-filter-todo"));
    expect(await screen.findByTestId("paper-notes-empty")).toBeInTheDocument();
    expect(screen.getByTestId("paper-notes-export-btn")).not.toBeDisabled();

    fireEvent.click(screen.getByTestId("paper-notes-filter-all"));
    fireEvent.change(screen.getByTestId("paper-notes-search-input"), {
      target: { value: "no-match-keyword" },
    });
    expect(await screen.findByTestId("paper-notes-empty")).toBeInTheDocument();
    expect(screen.getByTestId("paper-notes-export-btn")).not.toBeDisabled();
  });

  it("PdfViewer virtualizes continuous scroll pages (±2 buffer via IntersectionObserver) and toggles Single Page mode", async () => {
    await i18n.changeLanguage("en-US");
    const observedElements = new Map<Element, IntersectionObserverCallback>();

    class MockIntersectionObserver implements IntersectionObserver {
      readonly root: Element | Document | null = null;
      readonly rootMargin = "0px";
      readonly scrollMargin = "0px";
      readonly thresholds = [0, 0.25];
      private readonly cb: IntersectionObserverCallback;

      constructor(cb: IntersectionObserverCallback) {
        this.cb = cb;
      }
      observe(target: Element) {
        observedElements.set(target, this.cb);
      }
      unobserve(target: Element) {
        observedElements.delete(target);
      }
      disconnect() {
        for (const [el, cb] of observedElements.entries()) {
          if (cb === this.cb) observedElements.delete(el);
        }
      }
      takeRecords(): IntersectionObserverEntry[] {
        return [];
      }
    }

    globalThis.IntersectionObserver =
      MockIntersectionObserver as unknown as typeof IntersectionObserver;

    vi.mocked(loadPdfDocument).mockImplementation(
      () =>
        ({
          promise: Promise.resolve({
            numPages: 20,
            getPage: vi.fn(async (num: number) => ({
              pageNumber: num,
              getViewport: ({ scale }: { scale: number }) => ({
                width: 600 * scale,
                height: 800 * scale,
              }),
              render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
            })),
            cleanup: vi.fn(async () => {}),
          }),
          destroy: vi.fn(async () => {}),
        }) as unknown as ReturnType<typeof loadPdfDocument>,
    );

    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      return undefined;
    });

    renderWithProviders(
      <PdfViewer materialId="m_virt_20" page={1} totalPages={20} onPageChange={vi.fn()} />,
    );

    await screen.findByTestId("pdf-canvas");
    const page1El = screen.getByTestId("pdf-page-1");
    const page10El = screen.getByTestId("pdf-page-10");
    await waitFor(() => expect(observedElements.has(page1El)).toBe(true));

    // Page 1 visible -> pages 1..3 rendered, pages 4..20 are placeholders
    const cb = observedElements.get(page1El)!;
    act(() => {
      cb(
        [
          {
            isIntersecting: true,
            intersectionRatio: 1,
            target: page1El,
          } as unknown as IntersectionObserverEntry,
        ],
        {} as IntersectionObserver,
      );
    });

    await screen.findByTestId("pdf-canvas-2");
    await screen.findByTestId("pdf-canvas-3");
    expect(screen.getByTestId("pdf-page-placeholder-4")).toBeInTheDocument();
    expect(screen.getByTestId("pdf-page-placeholder-20")).toBeInTheDocument();
    expect(screen.queryByTestId("pdf-canvas-4")).not.toBeInTheDocument();

    // Scroll to page 10 -> pages 8..12 rendered, off-screen pages stay placeholders
    act(() => {
      cb(
        [
          {
            isIntersecting: false,
            intersectionRatio: 0,
            target: page1El,
          } as unknown as IntersectionObserverEntry,
          {
            isIntersecting: true,
            intersectionRatio: 1,
            target: page10El,
          } as unknown as IntersectionObserverEntry,
        ],
        {} as IntersectionObserver,
      );
    });

    await screen.findByTestId("pdf-canvas-8");
    await screen.findByTestId("pdf-canvas-10");
    await screen.findByTestId("pdf-canvas-12");
    expect(screen.getByTestId("pdf-page-placeholder-7")).toBeInTheDocument();
    expect(screen.getByTestId("pdf-page-placeholder-13")).toBeInTheDocument();

    // Toggle Single Page mode -> only active page renders, zero placeholders
    fireEvent.click(screen.getByTestId("pdf-view-mode-toggle"));
    expect(screen.getByTestId("pdf-scroll-container")).toHaveAttribute("data-view-mode", "single");
    expect(screen.queryByTestId("pdf-page-placeholder-13")).not.toBeInTheDocument();
    expect(screen.getByTestId("pdf-canvas")).toBeInTheDocument();
  });

  it("PdfViewer supports Ctrl+F cross-page search navigation and Fit Width / Fit Page controls", async () => {
    await i18n.changeLanguage("en-US");

    const pageTexts: Record<number, string> = {
      1: "Vector spaces and linear maps",
      2: "Matrix rank and Eigenvalues introduction",
      3: "Spectral Eigenvalues theorem proof",
    };

    vi.mocked(loadPdfDocument).mockImplementation(
      () =>
        ({
          promise: Promise.resolve({
            numPages: 3,
            getPage: vi.fn(async (num: number) => ({
              pageNumber: num,
              getViewport: ({ scale }: { scale: number }) => ({
                width: 600 * scale,
                height: 800 * scale,
              }),
              render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
              getTextContent: vi.fn(async () => ({
                items: [
                  {
                    str: pageTexts[num] ?? "",
                    transform: [12, 0, 0, 12, 40, 700],
                    width: 240,
                    height: 12,
                  },
                ],
                styles: {},
              })),
            })),
            cleanup: vi.fn(async () => {}),
          }),
          destroy: vi.fn(async () => {}),
        }) as unknown as ReturnType<typeof loadPdfDocument>,
    );

    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      return undefined;
    });

    const onPageChange = vi.fn();
    renderWithProviders(
      <PdfViewer materialId="m_find_3" page={1} totalPages={3} onPageChange={onPageChange} />,
    );

    await screen.findByTestId("pdf-canvas");

    // Open Ctrl+F search bar
    fireEvent.keyDown(window, { key: "f", ctrlKey: true });
    const findInput = await screen.findByTestId("pdf-find-input");
    fireEvent.change(findInput, { target: { value: "eigenvalues" } });

    await waitFor(() => expect(screen.getByTestId("pdf-find-count")).toHaveTextContent("1 / 2"));
    expect(onPageChange).toHaveBeenCalledWith(2);

    // Navigate next/prev matches
    fireEvent.click(screen.getByTestId("pdf-find-next"));
    expect(screen.getByTestId("pdf-find-count")).toHaveTextContent("2 / 2");
    expect(onPageChange).toHaveBeenCalledWith(3);

    fireEvent.click(screen.getByTestId("pdf-find-prev"));
    expect(screen.getByTestId("pdf-find-count")).toHaveTextContent("1 / 2");
    expect(onPageChange).toHaveBeenCalledWith(2);

    // Close find bar with Escape
    fireEvent.keyDown(findInput, { key: "Escape" });
    expect(screen.queryByTestId("pdf-find-bar")).not.toBeInTheDocument();

    // Test Fit Width and Fit Page zoom calculation with container dimensions
    const container = screen.getByTestId("pdf-scroll-container");
    Object.defineProperty(container, "clientWidth", { value: 948, configurable: true });
    Object.defineProperty(container, "clientHeight", { value: 448, configurable: true });
    fireEvent.click(screen.getByTestId("pdf-fit-width-btn"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("150%");
    fireEvent.click(screen.getByTestId("pdf-fit-page-btn"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("50%");
    fireEvent.click(screen.getByLabelText("Reset zoom"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("100%");
  });

  it("PdfViewer streams via ks-material:// in Tauri runtime and falls back to material_read_bytes on protocol failure", async () => {
    await i18n.changeLanguage("en-US");
    const originalUa = navigator.userAgent;
    const originalTauri = (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;

    Object.defineProperty(navigator, "userAgent", {
      value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/125.0.0.0",
      configurable: true,
    });
    (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {
      invoke: vi.fn(),
    };

    try {
      const readBytesSpy = vi.fn(() => [37, 80, 68, 70]);
      const loadCalls: unknown[] = [];

      vi.mocked(loadPdfDocument).mockImplementation((source: unknown) => {
        loadCalls.push(source);
        const isUrlSource = typeof source === "object" && source !== null && "url" in source;
        if (isUrlSource && (source as { url: string }).url.includes("m_fallback")) {
          return {
            promise: Promise.reject(new Error("ks-material protocol unavailable")),
            destroy: vi.fn(async () => {}),
          } as unknown as ReturnType<typeof loadPdfDocument>;
        }
        return {
          promise: Promise.resolve({
            numPages: 2,
            getPage: vi.fn(async (num: number) => ({
              pageNumber: num,
              getViewport: ({ scale }: { scale: number }) => ({
                width: 600 * scale,
                height: 800 * scale,
              }),
              render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
            })),
            cleanup: vi.fn(async () => {}),
          }),
          destroy: vi.fn(async () => {}),
        } as unknown as ReturnType<typeof loadPdfDocument>;
      });

      mockIPC((cmd) => {
        if (cmd === "material_read_bytes") return readBytesSpy();
        return undefined;
      });

      // Case 1: ks-material:// URL range streaming succeeds without calling material_read_bytes
      const { unmount } = renderWithProviders(
        <PdfViewer materialId="m_stream_ok" page={1} totalPages={2} onPageChange={vi.fn()} />,
      );
      await screen.findByTestId("pdf-canvas");
      expect(readBytesSpy).not.toHaveBeenCalled();
      expect(loadCalls[0]).toMatchObject({
        url: "http://ks-material.localhost/file/m_stream_ok",
        disableAutoFetch: true,
        disableStream: false,
      });
      unmount();

      // Case 2: ks-material:// URL fails -> gracefully falls back to material_read_bytes
      loadCalls.length = 0;
      renderWithProviders(
        <PdfViewer materialId="m_fallback" page={1} totalPages={2} onPageChange={vi.fn()} />,
      );
      await screen.findByTestId("pdf-canvas");
      expect(readBytesSpy).toHaveBeenCalledTimes(1);
      expect(loadCalls.length).toBeGreaterThanOrEqual(2);
      expect(loadCalls[0]).toMatchObject({
        url: "http://ks-material.localhost/file/m_fallback",
      });
      expect(loadCalls[1]).toBeInstanceOf(Uint8Array);
    } finally {
      Object.defineProperty(navigator, "userAgent", {
        value: originalUa,
        configurable: true,
      });
      (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = originalTauri;
    }
  });

  it("PdfViewer scrolls target page wrapper into view once async PDF finishes loading on deep-link page > 1", async () => {
    await i18n.changeLanguage("en-US");
    const scrolledTargets: Element[] = [];
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = vi.fn(function (this: Element) {
      scrolledTargets.push(this);
    });

    try {
      let resolveDoc!: (doc: unknown) => void;
      const deferredDoc = new Promise((resolve) => {
        resolveDoc = resolve;
      });

      vi.mocked(loadPdfDocument).mockImplementation(
        () =>
          ({
            promise: deferredDoc,
            destroy: vi.fn(async () => {}),
          }) as unknown as ReturnType<typeof loadPdfDocument>,
      );

      mockIPC((cmd) => {
        if (cmd === "material_read_bytes") return [37, 80, 68, 70];
        return undefined;
      });

      renderWithProviders(
        <PdfViewer materialId="m_deeplink_15" page={15} totalPages={20} onPageChange={vi.fn()} />,
      );

      // While document is still loading, page 15 has not yet been scrolled into view
      expect(scrolledTargets).toHaveLength(0);

      // Resolve PDF document asynchronously
      await act(async () => {
        resolveDoc({
          numPages: 20,
          getPage: vi.fn(async (num: number) => ({
            pageNumber: num,
            getViewport: ({ scale }: { scale: number }) => ({
              width: 600 * scale,
              height: 800 * scale,
            }),
            render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
          })),
          cleanup: vi.fn(async () => {}),
        });
      });

      await screen.findByTestId("pdf-canvas");
      const page15Wrapper = screen.getByTestId("pdf-page-15");
      await waitFor(() => expect(scrolledTargets).toContain(page15Wrapper));
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  it("PdfViewer continuous scroll avoids repainting retained pages across controlled page updates (1 -> 2 -> 3 -> 4) while re-rendering on zoom/doc switch and preserving selection, annotations, citations, search, and single-page mode", async () => {
    await i18n.changeLanguage("en-US");
    const observedElements = new Map<Element, IntersectionObserverCallback>();

    class MockIntersectionObserver implements IntersectionObserver {
      readonly root: Element | Document | null = null;
      readonly rootMargin = "0px";
      readonly scrollMargin = "0px";
      readonly thresholds = [0, 0.25];
      private readonly cb: IntersectionObserverCallback;

      constructor(cb: IntersectionObserverCallback) {
        this.cb = cb;
      }
      observe(target: Element) {
        observedElements.set(target, this.cb);
      }
      unobserve(target: Element) {
        observedElements.delete(target);
      }
      disconnect() {
        for (const [el, cb] of observedElements.entries()) {
          if (cb === this.cb) observedElements.delete(el);
        }
      }
      takeRecords(): IntersectionObserverEntry[] {
        return [];
      }
    }

    globalThis.IntersectionObserver =
      MockIntersectionObserver as unknown as typeof IntersectionObserver;

    type DocKey = "m_scroll_20" | "m_scroll_doc2";
    interface PageDrawStats {
      canvas: number;
      textLayer: number;
      canvasCancel: number;
      textLayerCancel: number;
    }

    const statsByDoc: Record<DocKey, Map<number, PageDrawStats>> = {
      m_scroll_20: new Map(),
      m_scroll_doc2: new Map(),
    };
    let activeDocKey: DocKey = "m_scroll_20";

    const getPageStats = (docKey: DocKey, pageNumber: number): PageDrawStats => {
      const map = statsByDoc[docKey];
      let entry = map.get(pageNumber);
      if (!entry) {
        entry = { canvas: 0, textLayer: 0, canvasCancel: 0, textLayerCancel: 0 };
        map.set(pageNumber, entry);
      }
      return entry;
    };

    const snapshotPages = (docKey: DocKey, pages: number[]): Record<number, PageDrawStats> => {
      const out: Record<number, PageDrawStats> = {};
      for (const p of pages) {
        out[p] = { ...getPageStats(docKey, p) };
      }
      return out;
    };

    textLayerHooks.onRender = (pageNum) => {
      getPageStats(activeDocKey, pageNum).textLayer += 1;
    };
    textLayerHooks.onCancel = (pageNum) => {
      getPageStats(activeDocKey, pageNum).textLayerCancel += 1;
    };

    const destroyDoc1 = vi.fn(async () => {});
    const destroyDoc2 = vi.fn(async () => {});

    const makeMockDoc = (docKey: DocKey, numPages: number) => ({
      numPages,
      getPage: vi.fn(async (num: number) => ({
        pageNumber: num,
        getViewport: ({ scale }: { scale: number }) => ({
          width: 600 * scale,
          height: 800 * scale,
        }),
        render: () => {
          getPageStats(docKey, num).canvas += 1;
          return {
            promise: Promise.resolve(),
            cancel: vi.fn(() => {
              getPageStats(docKey, num).canvasCancel += 1;
            }),
          };
        },
        getTextContent: vi.fn(async () => ({
          items: [
            {
              str:
                num === 15
                  ? "Page 15 target theorem statement"
                  : `Doc ${docKey} page ${num} selectable line`,
              transform: [12, 0, 0, 12, 40, 700],
              width: 260,
              height: 12,
            },
          ],
          styles: {},
        })),
      })),
      cleanup: vi.fn(async () => {}),
    });

    const doc1 = makeMockDoc("m_scroll_20", 20);
    const doc2 = makeMockDoc("m_scroll_doc2", 6);

    vi.mocked(loadPdfDocument).mockImplementation(() => {
      const key = activeDocKey;
      return {
        promise: Promise.resolve(key === "m_scroll_20" ? doc1 : doc2),
        destroy: key === "m_scroll_20" ? destroyDoc1 : destroyDoc2,
      } as unknown as ReturnType<typeof loadPdfDocument>;
    });

    mockIPC((cmd, args) => {
      if (cmd === "material_read_bytes") {
        const { id } = (args as { id?: string }) ?? {};
        if (id === "m_scroll_doc2") activeDocKey = "m_scroll_doc2";
        else if (id === "m_scroll_20") activeDocKey = "m_scroll_20";
        return [37, 80, 68, 70];
      }
      return undefined;
    });

    let fakeNow = 1_000_000;
    const nowSpy = vi.spyOn(Date, "now").mockImplementation(() => fakeNow);

    try {
      const initialCitation: PdfCitationHighlight = {
        chunkId: "ck_p3",
        pageStart: 3,
        pageEnd: 3,
        bboxJson: JSON.stringify([{ page: 3, bbox: [60, 80, 300, 160] }]),
      };

      const initialAnnotations: MaterialAnnotation[] = [
        {
          id: "ann_p2",
          materialId: "m_scroll_20",
          page: 2,
          kind: "highlight",
          color: "amber",
          quoteText: "Doc m_scroll_20 page 2 selectable line",
          noteText: "Retained note",
          rectsJson: JSON.stringify([{ x: 0.1, y: 0.2, width: 0.45, height: 0.04 }]),
          createdAt: 1000,
          updatedAt: 1000,
        },
        {
          id: "bm_p3",
          materialId: "m_scroll_20",
          page: 3,
          kind: "bookmark",
          color: "amber",
          quoteText: "",
          noteText: "",
          rectsJson: null,
          createdAt: 1000,
          updatedAt: 1000,
        },
      ];

      let setHarnessMaterial!: (nextId: DocKey, nextTotal: number) => void;
      const createdHighlights: PdfHighlightCreatePayload[] = [];

      function ControlledPdfHarness() {
        const [materialId, setMaterialId] = useState<DocKey>("m_scroll_20");
        const [totalPages, setTotalPages] = useState(20);
        const [controlledPage, setControlledPage] = useState(1);
        const [annotations, setAnnotations] = useState<MaterialAnnotation[]>(initialAnnotations);

        setHarnessMaterial = (nextId: DocKey, nextTotal: number) => {
          activeDocKey = nextId;
          setMaterialId(nextId);
          setTotalPages(nextTotal);
          setControlledPage(1);
        };

        return (
          <PdfViewer
            materialId={materialId}
            page={controlledPage}
            totalPages={totalPages}
            activeCitation={materialId === "m_scroll_20" ? initialCitation : null}
            annotations={materialId === "m_scroll_20" ? annotations : []}
            onPageChange={setControlledPage}
            onCreateHighlight={(payload) => {
              createdHighlights.push(payload);
              setAnnotations((prev) => [
                ...prev,
                {
                  id: `ann_created_${prev.length + 1}`,
                  materialId,
                  page: payload.page,
                  kind: "highlight",
                  color: payload.color,
                  quoteText: payload.quoteText,
                  noteText: payload.noteText,
                  rectsJson: payload.rectsJson,
                  createdAt: 2000,
                  updatedAt: 2000,
                },
              ]);
            }}
          />
        );
      }

      renderWithProviders(<ControlledPdfHarness />);

      await screen.findByTestId("pdf-canvas");
      const scrollContainer = screen.getByTestId("pdf-scroll-container");
      Object.defineProperty(scrollContainer, "clientWidth", { value: 900, configurable: true });
      Object.defineProperty(scrollContainer, "clientHeight", { value: 900, configurable: true });

      for (let p = 1; p <= 20; p++) {
        const wrapper = screen.getByTestId(`pdf-page-${p}`);
        Object.defineProperty(wrapper, "offsetTop", {
          value: (p - 1) * 820,
          configurable: true,
        });
        Object.defineProperty(wrapper, "offsetHeight", {
          value: 800,
          configurable: true,
        });
      }

      const page1Wrapper = screen.getByTestId("pdf-page-1");
      await waitFor(() => expect(observedElements.has(page1Wrapper)).toBe(true));

      const emitVisibleRange = (entering: number[], leaving: number[]) => {
        const cb = observedElements.get(page1Wrapper)!;
        const entries: IntersectionObserverEntry[] = [
          ...leaving.map(
            (p) =>
              ({
                isIntersecting: false,
                intersectionRatio: 0,
                target: screen.getByTestId(`pdf-page-${p}`),
              }) as unknown as IntersectionObserverEntry,
          ),
          ...entering.map(
            (p) =>
              ({
                isIntersecting: true,
                intersectionRatio: 1,
                target: screen.getByTestId(`pdf-page-${p}`),
              }) as unknown as IntersectionObserverEntry,
          ),
        ];
        cb(entries, {} as IntersectionObserver);
      };

      // Phase A: Initial stabilization with pages [1, 2] visible -> mounted window 1..4
      act(() => {
        emitVisibleRange([1, 2], []);
      });

      await waitFor(() => {
        for (const p of [1, 2, 3, 4]) {
          const st = getPageStats("m_scroll_20", p);
          expect(st.canvas).toBe(1);
          expect(st.textLayer).toBe(1);
        }
      });

      expect(snapshotPages("m_scroll_20", [1, 2, 3, 4, 5, 6, 7])).toEqual({
        1: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        2: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        3: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        4: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        5: { canvas: 0, textLayer: 0, canvasCancel: 0, textLayerCancel: 0 },
        6: { canvas: 0, textLayer: 0, canvasCancel: 0, textLayerCancel: 0 },
        7: { canvas: 0, textLayer: 0, canvasCancel: 0, textLayerCancel: 0 },
      });

      const page3TextLayer = screen.getByTestId("pdf-text-layer-3");
      const page3SpanBeforeScroll = page3TextLayer.querySelector("span");
      expect(page3SpanBeforeScroll).not.toBeNull();

      // Phase B1: Continuous scroll 1 -> 2 (visible [2, 3], controlled page updates to 2 -> mounted window 1..5)
      fakeNow += 500;
      act(() => {
        Object.defineProperty(scrollContainer, "scrollTop", { value: 820, configurable: true });
        fireEvent.scroll(scrollContainer);
        emitVisibleRange([2, 3], [1]);
      });

      expect(screen.getByRole("spinbutton")).toHaveValue(2);
      await waitFor(() => {
        expect(getPageStats("m_scroll_20", 5).textLayer).toBeGreaterThanOrEqual(1);
        for (const p of [1, 2, 3, 4, 5]) {
          const st = getPageStats("m_scroll_20", p);
          expect(st.textLayer).toBe(st.canvas);
        }
      });

      // Phase B2: Continuous scroll 2 -> 3 (visible [3, 4], controlled page updates to 3 -> mounted window 1..6)
      fakeNow += 500;
      act(() => {
        Object.defineProperty(scrollContainer, "scrollTop", { value: 1640, configurable: true });
        fireEvent.scroll(scrollContainer);
        emitVisibleRange([3, 4], [2]);
      });

      expect(screen.getByRole("spinbutton")).toHaveValue(3);
      await waitFor(() => {
        expect(getPageStats("m_scroll_20", 6).textLayer).toBeGreaterThanOrEqual(1);
        for (const p of [1, 2, 3, 4, 5, 6]) {
          const st = getPageStats("m_scroll_20", p);
          expect(st.textLayer).toBe(st.canvas);
        }
      });

      // Core assertion: retained intersection pages (1..4 across 1->2->3, and 5 across 2->3) have ZERO extra canvas/textLayer draws and ZERO cancels;
      // newly entering pages (5, 6) drew exactly once.
      expect(snapshotPages("m_scroll_20", [1, 2, 3, 4, 5, 6, 7])).toEqual({
        1: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        2: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        3: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        4: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        5: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        6: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        7: { canvas: 0, textLayer: 0, canvasCancel: 0, textLayerCancel: 0 },
      });
      for (let p = 8; p <= 20; p++) {
        expect(getPageStats("m_scroll_20", p)).toEqual({
          canvas: 0,
          textLayer: 0,
          canvasCancel: 0,
          textLayerCancel: 0,
        });
      }

      // Text-layer DOM span on retained page 3 was never destroyed/recreated during scroll
      expect(page3SpanBeforeScroll!.isConnected).toBe(true);

      // Phase B3: Scroll 3 -> 4 (visible [4, 5], controlled page updates to 4 -> mounted window 2..7; page 1 evicts cleanly)
      fakeNow += 500;
      act(() => {
        Object.defineProperty(scrollContainer, "scrollTop", { value: 2460, configurable: true });
        fireEvent.scroll(scrollContainer);
        emitVisibleRange([4, 5], [3]);
      });

      expect(screen.getByRole("spinbutton")).toHaveValue(4);
      await waitFor(() => {
        expect(getPageStats("m_scroll_20", 7).textLayer).toBe(1);
      });
      expect(screen.getByTestId("pdf-page-placeholder-1")).toBeInTheDocument();
      expect(snapshotPages("m_scroll_20", [1, 2, 3, 4, 5, 6, 7])).toEqual({
        1: { canvas: 1, textLayer: 1, canvasCancel: 1, textLayerCancel: 1 },
        2: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        3: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        4: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        5: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        6: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
        7: { canvas: 1, textLayer: 1, canvasCancel: 0, textLayerCancel: 0 },
      });

      // Phase C: Persisted annotations, bookmark badge, citation positioning, text selection -> highlight, zoom re-render, Ctrl+F jump, single-page mode
      expect(screen.getByTestId("pdf-annotation-highlight-ann_p2")).toBeInTheDocument();
      expect(screen.getByTestId("pdf-page-bookmark-badge-3")).toBeInTheDocument();
      expect(screen.getByTestId("pdf-bbox-highlight")).toHaveStyle({
        left: "60px",
        top: "80px",
        width: "240px",
        height: "80px",
      });

      // Select preserved span on page 3 and save an emerald highlight
      const range = document.createRange();
      range.setStart(page3SpanBeforeScroll!.firstChild!, 0);
      range.setEnd(
        page3SpanBeforeScroll!.firstChild!,
        page3SpanBeforeScroll!.textContent!.length,
      );
      const rect = {
        top: 140,
        left: 90,
        bottom: 158,
        right: 290,
        width: 200,
        height: 18,
        x: 90,
        y: 140,
        toJSON: () => ({}),
      } as DOMRect;
      range.getBoundingClientRect = () => rect;
      range.getClientRects = () => [rect] as unknown as DOMRectList;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(scrollContainer);

      fireEvent.click(await screen.findByTestId("pdf-highlight-swatch-emerald"));
      await waitFor(() => expect(createdHighlights).toHaveLength(1));
      expect(createdHighlights[0]).toMatchObject({
        page: 3,
        color: "emerald",
        quoteText: "Doc m_scroll_20 page 3 selectable line",
      });
      expect(await screen.findByTestId("pdf-annotation-highlight-ann_created_3")).toBeInTheDocument();

      // Zoom in (100% -> 125%): mounted pages 2..7 cancel previous tasks and re-render at 1.25x, scaling citation bbox
      fireEvent.click(screen.getByLabelText("Zoom in"));
      expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("125%");
      await waitFor(() => {
        for (const p of [2, 3, 4, 5, 6, 7]) {
          expect(getPageStats("m_scroll_20", p)).toEqual({
            canvas: 2,
            textLayer: 2,
            canvasCancel: 1,
            textLayerCancel: 1,
          });
        }
      });
      expect(screen.getByTestId("pdf-bbox-highlight")).toHaveStyle({
        left: "75px",
        top: "100px",
        width: "300px",
        height: "100px",
      });

      // Ctrl+F cross-page search jump to page 15
      fireEvent.keyDown(window, { key: "f", ctrlKey: true });
      const findInput = await screen.findByTestId("pdf-find-input");
      fireEvent.change(findInput, { target: { value: "Page 15 target" } });
      await waitFor(() => {
        expect(screen.getByTestId("pdf-find-count")).toHaveTextContent("1 / 1");
        expect(screen.getByRole("spinbutton")).toHaveValue(15);
      });
      fireEvent.keyDown(findInput, { key: "Escape" });

      // Single-page mode toggle renders only active page 15
      fireEvent.click(screen.getByTestId("pdf-view-mode-toggle"));
      expect(scrollContainer).toHaveAttribute("data-view-mode", "single");
      expect(screen.getByTestId("pdf-canvas")).toBeInTheDocument();
      expect(screen.queryByTestId("pdf-page-placeholder-1")).not.toBeInTheDocument();

      // Phase D: Switch back to continuous mode and switch document -> cleans up doc1 and renders doc2 cleanly
      fireEvent.click(screen.getByTestId("pdf-view-mode-toggle"));
      await waitFor(() => expect(getPageStats("m_scroll_20", 15).textLayer).toBeGreaterThanOrEqual(1));
      const doc1Page15CancelsBeforeSwitch = getPageStats("m_scroll_20", 15).canvasCancel;

      act(() => {
        setHarnessMaterial("m_scroll_doc2", 6);
      });

      await waitFor(() => {
        expect(destroyDoc1).toHaveBeenCalledTimes(1);
        expect(getPageStats("m_scroll_doc2", 1)).toEqual({
          canvas: 1,
          textLayer: 1,
          canvasCancel: 0,
          textLayerCancel: 0,
        });
      });
      expect(getPageStats("m_scroll_20", 15).canvasCancel).toBeGreaterThan(
        doc1Page15CancelsBeforeSwitch,
      );
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("PdfViewer ignores stale async render errors from non-active retained pages and previous documents without overwriting active page state", async () => {
    await i18n.changeLanguage("en-US");
    const observedElements = new Map<Element, IntersectionObserverCallback>();

    class MockIntersectionObserver implements IntersectionObserver {
      readonly root: Element | Document | null = null;
      readonly rootMargin = "0px";
      readonly scrollMargin = "0px";
      readonly thresholds = [0, 0.25];
      private readonly cb: IntersectionObserverCallback;

      constructor(cb: IntersectionObserverCallback) {
        this.cb = cb;
      }
      observe(target: Element) {
        observedElements.set(target, this.cb);
      }
      unobserve(target: Element) {
        observedElements.delete(target);
      }
      disconnect() {
        for (const [el, cb] of observedElements.entries()) {
          if (cb === this.cb) observedElements.delete(el);
        }
      }
      takeRecords(): IntersectionObserverEntry[] {
        return [];
      }
    }

    globalThis.IntersectionObserver =
      MockIntersectionObserver as unknown as typeof IntersectionObserver;

    let rejectDoc1Page1Render!: (err: Error) => void;
    const doc1Page1Deferred = new Promise<void>((_, reject) => {
      rejectDoc1Page1Render = reject;
    });
    const renderPage1 = vi.fn(() => Promise.resolve()).mockReturnValueOnce(doc1Page1Deferred);
    const doc1Page1CancelSpy = vi.fn();

    let rejectDoc1Page2GetPage!: (err: Error) => void;
    const doc1Page2LateDeferred = new Promise<never>((_, reject) => {
      rejectDoc1Page2GetPage = reject;
    });
    let holdDoc1Page2 = false;

    const doc1 = {
      numPages: 6,
      getPage: vi.fn((num: number) => {
        if (num === 2 && holdDoc1Page2) {
          return doc1Page2LateDeferred;
        }
        return Promise.resolve({
          pageNumber: num,
          getViewport: ({ scale }: { scale: number }) => ({
            width: 600 * scale,
            height: 800 * scale,
          }),
          render: () => ({
            promise: num === 1 ? renderPage1() : Promise.resolve(),
            cancel: num === 1 ? doc1Page1CancelSpy : vi.fn(),
          }),
        });
      }),
      cleanup: vi.fn(async () => {}),
    };

    const doc2 = {
      numPages: 6,
      getPage: vi.fn(async (num: number) => {
        if (num === 3) {
          throw new Error("Active doc2 page 3 stream error");
        }
        return {
          pageNumber: num,
          getViewport: ({ scale }: { scale: number }) => ({
            width: 600 * scale,
            height: 800 * scale,
          }),
          render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
        };
      }),
      cleanup: vi.fn(async () => {}),
    };

    let currentDoc = doc1;
    vi.mocked(loadPdfDocument).mockImplementation(
      () =>
        ({
          promise: Promise.resolve(currentDoc),
          destroy: vi.fn(async () => {}),
        }) as unknown as ReturnType<typeof loadPdfDocument>,
    );

    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      return undefined;
    });

    const { rerender } = renderWithProviders(
      <PdfViewer materialId="m_stale_doc1" page={1} totalPages={6} onPageChange={vi.fn()} />,
    );

    await screen.findByTestId("pdf-canvas");
    const page1El = screen.getByTestId("pdf-page-1");
    await waitFor(() => expect(observedElements.has(page1El)).toBe(true));

    // Mount virtual buffer 1..4 while active page is 1 (page 1 render promise is still pending)
    act(() => {
      observedElements.get(page1El)!(
        [
          {
            isIntersecting: true,
            intersectionRatio: 1,
            target: page1El,
          } as unknown as IntersectionObserverEntry,
          {
            isIntersecting: true,
            intersectionRatio: 1,
            target: screen.getByTestId("pdf-page-2"),
          } as unknown as IntersectionObserverEntry,
        ],
        {} as IntersectionObserver,
      );
    });
    await screen.findByTestId("pdf-canvas-2");

    // User scrolls to page 2 (page 1 stays retained in buffer 1..4 without cancelling its in-flight render), then page 1's pending render rejects late
    rerender(
      <PdfViewer materialId="m_stale_doc1" page={2} totalPages={6} onPageChange={vi.fn()} />,
    );
    expect(screen.getByTestId("pdf-canvas")).toBeInTheDocument();
    expect(doc1Page1CancelSpy).not.toHaveBeenCalled();

    await act(async () => {
      rejectDoc1Page1Render(new Error("Stale page 1 render failure"));
      await Promise.resolve();
    });
    expect(screen.queryByText(/Stale page 1 render failure/)).not.toBeInTheDocument();
    expect(screen.getByTestId("pdf-canvas")).toBeInTheDocument();

    // A retained page whose background render failed must recover on activation.
    expect(renderPage1).toHaveBeenCalledTimes(1);
    rerender(
      <PdfViewer materialId="m_stale_doc1" page={1} totalPages={6} onPageChange={vi.fn()} />,
    );
    await waitFor(() => expect(renderPage1).toHaveBeenCalledTimes(2));
    rerender(
      <PdfViewer materialId="m_stale_doc1" page={2} totalPages={6} onPageChange={vi.fn()} />,
    );
    expect(doc1.getPage.mock.calls.filter(([p]) => p === 2)).toHaveLength(1);

    // Zoom triggers a fresh getPage(2) on doc1 that hangs, then user switches to doc2 page 2 before doc1 rejects
    holdDoc1Page2 = true;
    doc1.getPage.mockClear();
    fireEvent.click(screen.getByLabelText("Zoom in"));
    await waitFor(() => expect(doc1.getPage).toHaveBeenCalledWith(2));

    currentDoc = doc2;
    rerender(
      <PdfViewer materialId="m_stale_doc2" page={2} totalPages={6} onPageChange={vi.fn()} />,
    );
    await waitFor(() => expect(doc2.getPage).toHaveBeenCalledWith(2));
    await screen.findByTestId("pdf-canvas");

    // Navigate doc2 to corrupted page 3 so doc2 displays its genuine active-page error, then reject doc1's hung page 2
    rerender(
      <PdfViewer materialId="m_stale_doc2" page={3} totalPages={6} onPageChange={vi.fn()} />,
    );
    expect(await screen.findByText(/Active doc2 page 3 stream error/)).toBeInTheDocument();

    await act(async () => {
      rejectDoc1Page2GetPage(new Error("Stale doc1 page 2 late failure"));
      await Promise.resolve();
    });
    expect(screen.getByText(/Active doc2 page 3 stream error/)).toBeInTheDocument();
    expect(screen.queryByText(/Stale doc1 page 2 late failure/)).not.toBeInTheDocument();
  });
});
