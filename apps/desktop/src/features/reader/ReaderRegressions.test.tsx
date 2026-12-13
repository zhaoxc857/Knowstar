import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { PaperNoteView, PaperView, SectionNode, SlideImage } from "@/lib/ipc";
import { loadPdfDocument } from "@/lib/pdf";
import { renderWithProviders } from "@/test/testUtils";
import { PaperNotesPanel } from "./PaperNotesPanel";
import { PdfViewer } from "./PdfViewer";
import { SlideViewer } from "./SlideViewer";
import { TextReader } from "./TextReader";

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: vi.fn(),
}));

describe("W2-S8 Reader Viewers & PaperNotesPanel Regressions", () => {
  const originalIntersectionObserver = globalThis.IntersectionObserver;

  afterEach(async () => {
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
});
