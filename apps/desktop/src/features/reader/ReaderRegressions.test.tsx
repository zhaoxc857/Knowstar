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
});
