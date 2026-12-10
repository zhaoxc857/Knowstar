import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Route, useNavigate } from "react-router";
import i18n from "@/i18n";
import type { AgentSessionStartInput } from "@/lib/agentIpc";
import type { Material, MaterialDetail, SearchHit } from "@/lib/ipc";
import { loadPdfDocument } from "@/lib/pdf";
import { renderWithProviders } from "@/test/testUtils";
import { MaterialReaderPage } from "./MaterialReaderPage";

const mockRender = vi.fn(() => ({
  promise: Promise.resolve(),
  cancel: vi.fn(),
}));

const mockGetPage = vi.fn(async (pageNum: number) => ({
  pageNumber: pageNum,
  getViewport: ({ scale }: { scale: number }) => ({ width: 600 * scale, height: 800 * scale }),
  render: mockRender,
}));

const mockLoadingTaskDestroy = vi.fn(async () => {});

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: vi.fn(() => ({
    promise: Promise.resolve({
      numPages: 5,
      getPage: mockGetPage,
      cleanup: vi.fn(async () => {}),
    }),
    destroy: mockLoadingTaskDestroy,
  })),
}));

function makeMaterial(overrides: Partial<Material> = {}): Material {
  return {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Linear Algebra Notes",
    filePath: "/docs/la.pdf",
    sha256: "deadbeef",
    pageCount: 5,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
    ...overrides,
  };
}

describe("MaterialReaderPage", () => {
  beforeEach(() => {
    mockRender.mockClear();
    mockGetPage.mockClear();
    mockLoadingTaskDestroy.mockClear();
  });

  afterEach(async () => {
    clearMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("renders PDF reader with zoom, page navigation, outline jump, and search citation jump", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ kind: "pdf", pageCount: 5 }),
      sections: [
        { id: "s1", materialId: "m1", parentId: null, ord: 0, level: 1, title: "Chapter 1: Vectors", pageStart: 1, pageEnd: 2 },
        { id: "s2", materialId: "m1", parentId: null, ord: 1, level: 1, title: "Chapter 2: Matrices", pageStart: 4, pageEnd: 5 },
      ],
      slideImages: [],
      textContent: null,
    };
    const hit: SearchHit = {
      chunkId: "ck1",
      materialId: "m1",
      materialTitle: "Linear Algebra Notes",
      courseId: "c1",
      sectionId: "s2",
      sectionTitle: "Chapter 2: Matrices",
      pageStart: 4,
      pageEnd: 5,
      bboxJson: null,
      snippet: "Matrix multiplication is associative.",
      score: 0.92,
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "rag_search") return [hit];
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m1",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("pdf-viewer");
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(1));

    // Zoom in and reset
    fireEvent.click(screen.getByLabelText("放大"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("125%");
    fireEvent.click(screen.getByLabelText("重置缩放"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("100%");

    // Next page
    fireEvent.click(screen.getByLabelText("下一页"));
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(2));

    // Outline click jump to page 4
    fireEvent.click(screen.getByText("Chapter 2: Matrices"));
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(4));

    // Search citation click jump
    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "Matrix" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);

    const hitBtn = await screen.findByText("Matrix multiplication is associative.");
    fireEvent.click(hitBtn);
    await screen.findByTestId("active-citation-banner");
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(4));
  });

  it("renders PPTX SlideViewer with thumbnails, speaker notes, and keyboard navigation", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_ppt", kind: "pptx", title: "Deck 1", pageCount: 2 }),
      sections: [
        { id: "s1", materialId: "m_ppt", parentId: null, ord: 0, level: 1, title: "Intro", pageStart: 1, pageEnd: 1 },
        { id: "s2", materialId: "m_ppt", parentId: null, ord: 1, level: 1, title: "Summary", pageStart: 2, pageEnd: 2 },
      ],
      slideImages: [
        { page: 1, imagePath: "slide1.png", notes: "Welcome remarks" },
        { page: 2, imagePath: "slide2.png", notes: "Key takeaways on slide 2" },
      ],
      textContent: null,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_slide_image") {
        const page = (args as { page: number }).page;
        return `data:image/png;base64,SLIDE_${page}`;
      }
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_ppt",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("slide-viewer");
    await waitFor(() =>
      expect(screen.getByTestId("slide-main-image")).toHaveAttribute(
        "src",
        "data:image/png;base64,SLIDE_1",
      ),
    );
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Welcome remarks");

    // Click thumbnail 2
    fireEvent.click(screen.getByTestId("slide-thumb-2"));
    await waitFor(() =>
      expect(screen.getByTestId("slide-main-image")).toHaveAttribute(
        "src",
        "data:image/png;base64,SLIDE_2",
      ),
    );
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Key takeaways on slide 2");

    // Keyboard ArrowLeft back to slide 1
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    await waitFor(() =>
      expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Welcome remarks"),
    );
  });

  it("renders MD TextReader with section scrollIntoView, visionSkippedReason banner, and legacy guidance", async () => {
    const scrollSpy = vi.fn();
    Element.prototype.scrollIntoView = scrollSpy;

    const detail: MaterialDetail = {
      material: makeMaterial({
        id: "m_md",
        kind: "md",
        title: "Study Guide",
        pageCount: 2,
        visionSkippedReason: "No vision model configured",
        warnings: ["legacy_format_needs_libreoffice"],
      }),
      sections: [
        { id: "sec1", materialId: "m_md", parentId: null, ord: 0, level: 1, title: "Part One", pageStart: 1, pageEnd: 1 },
        { id: "sec2", materialId: "m_md", parentId: null, ord: 1, level: 1, title: "Part Two", pageStart: 2, pageEnd: 2 },
      ],
      slideImages: [],
      textContent: "# Part One\n\nFirst part body.\n\n# Part Two\n\nSecond part body.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return detail;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_md",
      path: "/reader/:materialId",
      extraRoutes: [<Route key="settings" path="/settings" element={<div>Settings Page</div>} />],
    });

    await screen.findByTestId("text-reader");
    expect(screen.getByTestId("vision-skipped-banner")).toHaveTextContent("图像内容可能缺失");
    expect(screen.getByTestId("vision-skipped-banner")).toHaveTextContent("No vision model configured");
    expect(screen.getByTestId("legacy-format-guidance")).toHaveTextContent("LibreOffice");

    // Jump to Part Two via outline
    fireEvent.click(within(screen.getByTestId("outline-sidebar")).getByRole("button", { name: /Part Two/ }));
    await waitFor(() => expect(scrollSpy).toHaveBeenCalled());
  });

  it("resets pdfNumPages and activeHit when switching from a 25-page PDF to a 2-page MD", async () => {
    vi.mocked(loadPdfDocument).mockImplementationOnce(
      () =>
        ({
          promise: Promise.resolve({
            numPages: 25,
            getPage: mockGetPage,
            cleanup: vi.fn(async () => {}),
          }),
          destroy: mockLoadingTaskDestroy,
        }) as unknown as ReturnType<typeof loadPdfDocument>,
    );

    const pdfDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_pdf25", kind: "pdf", title: "Big Book", pageCount: 25 }),
      sections: [
        { id: "sp1", materialId: "m_pdf25", parentId: null, ord: 0, level: 1, title: "Intro", pageStart: 1, pageEnd: 25 },
      ],
      slideImages: [],
      textContent: null,
    };
    const mdDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_md2", kind: "md", title: "Short Note", pageCount: 2 }),
      sections: [
        { id: "sm1", materialId: "m_md2", parentId: null, ord: 0, level: 1, title: "Summary", pageStart: 1, pageEnd: 2 },
      ],
      slideImages: [],
      textContent: "# Summary\n\nTwo pages only.",
    };
    const hits: SearchHit[] = [
      {
        chunkId: "ck_pdf",
        materialId: "m_pdf25",
        materialTitle: "Big Book",
        courseId: "c1",
        sectionId: "sp1",
        sectionTitle: "Intro",
        pageStart: 3,
        pageEnd: 3,
        bboxJson: null,
        snippet: "PDF hit on page 3",
        score: 0.95,
      },
      {
        chunkId: "ck_md",
        materialId: "m_md2",
        materialTitle: "Short Note",
        courseId: "c1",
        sectionId: "sm1",
        sectionTitle: "Summary",
        pageStart: 1,
        pageEnd: 2,
        bboxJson: null,
        snippet: "Cross-material MD hit",
        score: 0.9,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "m_pdf25" ? pdfDetail : mdDetail;
      }
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "rag_search") return hits;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_pdf25",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("pdf-viewer");
    await waitFor(() => expect(screen.getByText("共 25 页")).toBeInTheDocument());

    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "hit" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);

    fireEvent.click(await screen.findByText("PDF hit on page 3"));
    await screen.findByTestId("active-citation-banner");

    fireEvent.click(screen.getByText("Cross-material MD hit"));
    await screen.findByTestId("text-reader");
    expect(screen.getByText("共 2 页")).toBeInTheDocument();
    expect(screen.queryByText("共 25 页")).not.toBeInTheDocument();
    expect(screen.queryByTestId("active-citation-banner")).not.toBeInTheDocument();
  });

  it("picks deepest overlapping section, scrolls on same-page citation re-click, and shows textEmpty when textContent is null", async () => {
    const scrollSpy = vi.fn();
    Element.prototype.scrollIntoView = scrollSpy;

    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_overlap", kind: "md", title: "Nested Doc", pageCount: 10 }),
      sections: [
        { id: "sec_parent", materialId: "m_overlap", parentId: null, ord: 0, level: 1, title: "Chapter 1", pageStart: 1, pageEnd: 10 },
        { id: "sec_child", materialId: "m_overlap", parentId: "sec_parent", ord: 1, level: 2, title: "Section 1.2", pageStart: 5, pageEnd: 7 },
      ],
      slideImages: [],
      textContent: "# Chapter 1\n\nBody.\n\n## Section 1.2\n\nDetails.",
    };
    const samePageHit: SearchHit = {
      chunkId: "ck_same",
      materialId: "m_overlap",
      materialTitle: "Nested Doc",
      courseId: "c1",
      sectionId: "sec_child",
      sectionTitle: "Section 1.2",
      pageStart: 6,
      pageEnd: 6,
      bboxJson: null,
      snippet: "Same page citation snippet",
      score: 0.91,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        if (id === "m_null_text") {
          return {
            material: makeMaterial({ id: "m_null_text", kind: "md", title: "No Text", pageCount: 2 }),
            sections: [
              { id: "s_only", materialId: "m_null_text", parentId: null, ord: 0, level: 1, title: "Only Section", pageStart: 1, pageEnd: 2 },
            ],
            slideImages: [],
            textContent: null,
          };
        }
        return detail;
      }
      if (cmd === "rag_search") return [samePageHit];
      return undefined;
    });

    const { unmount } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_overlap?page=6",
      path: "/reader/:materialId",
    });

    const textReader = await screen.findByTestId("text-reader");
    const childPill = within(textReader).getByRole("button", { name: /Section 1\.2/ });
    const parentPill = within(textReader).getByRole("button", { name: /Chapter 1/ });
    expect(childPill.className).toContain("border-primary");
    expect(parentPill.className).not.toContain("border-primary");

    scrollSpy.mockClear();
    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "Same" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);
    const hitBtn = await screen.findByText("Same page citation snippet");

    fireEvent.click(hitBtn);
    await waitFor(() => expect(scrollSpy).toHaveBeenCalledTimes(1));

    // Re-click the exact same hit on the already-displayed page/section
    fireEvent.click(hitBtn);
    await waitFor(() => expect(scrollSpy).toHaveBeenCalledTimes(2));
    unmount();

    // Null textContent with sections still shows reader.textEmpty and section pills
    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_null_text",
      path: "/reader/:materialId",
    });
    const emptyReader = await screen.findByTestId("text-reader");
    expect(within(emptyReader).getByTestId("text-empty")).toHaveTextContent("暂无可显示的文本内容。");
    expect(within(emptyReader).getByRole("button", { name: /Only Section/ })).toBeInTheDocument();
  });

  it("shows extraWarnings alongside visionSkippedReason, localizes vision codes, hides configure on disabled, and renders failed banner", async () => {
    const disabledDetail: MaterialDetail = {
      material: makeMaterial({
        id: "m_disabled_warn",
        kind: "md",
        title: "Warned Doc",
        pageCount: 1,
        parseStatus: "failed",
        visionSkippedReason: "disabled",
        warnings: ["disabled", "Corrupted embedded font on page 2"],
      }),
      sections: [],
      slideImages: [],
      textContent: "Some text",
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        if (id === "m_no_key") {
          return {
            material: makeMaterial({
              id: "m_no_key",
              kind: "md",
              visionSkippedReason: "missing_api_key",
              warnings: [],
            }),
            sections: [],
            slideImages: [],
            textContent: "Body",
          };
        }
        return disabledDetail;
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_disabled_warn",
      path: "/reader/:materialId",
    });

    const visionBanner = await screen.findByTestId("vision-skipped-banner");
    expect(visionBanner).toHaveTextContent("本次导入未启用图像理解。");
    expect(within(visionBanner).queryByRole("link", { name: /去配置识图模型/ })).not.toBeInTheDocument();

    const extraBanner = screen.getByTestId("extra-warnings-banner");
    expect(extraBanner).toHaveTextContent("Corrupted embedded font on page 2");
    expect(extraBanner).not.toHaveTextContent("disabled");

    expect(screen.getByTestId("material-failed-banner")).toHaveTextContent("该资料解析失败");
    unmount();

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_no_key",
      path: "/reader/:materialId",
    });
    const noKeyBanner = await screen.findByTestId("vision-skipped-banner");
    expect(noKeyBanner).toHaveTextContent("已配置的识图模型缺少 API Key。");
    expect(within(noKeyBanner).getByRole("link", { name: /去配置识图模型/ })).toBeInTheDocument();
  });

  it("clamps ?page=999 in PdfViewer input, resets invalid ?page=-5/abc to 1, and clamps SlideViewer to last slide", async () => {
    const pdfDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_pdf5", kind: "pdf", title: "5-Page PDF", pageCount: 5 }),
      sections: [],
      slideImages: [],
      textContent: null,
    };
    const pptDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_ppt2", kind: "pptx", title: "Deck 2", pageCount: 2 }),
      sections: [],
      slideImages: [
        { page: 1, imagePath: "s1.png", notes: "Slide one" },
        { page: 2, imagePath: "s2.png", notes: "Slide two" },
      ],
      textContent: null,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "m_ppt2" ? pptDetail : pdfDetail;
      }
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "material_read_slide_image") {
        const page = (args as { page: number }).page;
        return `data:image/png;base64,SLIDE_${page}`;
      }
      return undefined;
    });

    function PdfNavHarness() {
      const nav = useNavigate();
      return (
        <>
          <button type="button" onClick={() => nav("/reader/m_pdf5?page=-5")}>
            go-neg
          </button>
          <button type="button" onClick={() => nav("/reader/m_pdf5?page=abc")}>
            go-abc
          </button>
          <MaterialReaderPage />
        </>
      );
    }

    const { unmount } = renderWithProviders(<PdfNavHarness />, {
      route: "/reader/m_pdf5?page=999",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("pdf-viewer");
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(5));
    const pageInput = screen.getByLabelText("跳转到页") as HTMLInputElement;
    await waitFor(() => expect(pageInput).toHaveValue(5));

    act(() => {
      fireEvent.click(screen.getByText("go-neg"));
    });
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(1));
    await waitFor(() => expect(pageInput).toHaveValue(1));

    act(() => {
      fireEvent.click(screen.getByText("go-abc"));
    });
    await waitFor(() => expect(pageInput).toHaveValue(1));
    unmount();

    // SlideViewer ?page=99 clamps to last slide (Slide 2)
    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_ppt2?page=99",
      path: "/reader/:materialId",
    });
    await screen.findByTestId("slide-viewer");
    await waitFor(() =>
      expect(screen.getByTestId("slide-main-image")).toHaveAttribute(
        "src",
        "data:image/png;base64,SLIDE_2",
      ),
    );
    expect(screen.getByText("第 2 / 2 页")).toBeInTheDocument();
  });

  it("routes ready converted .ppt to SlideViewer and ready converted .doc to TextReader without LegacyFormatBanner", async () => {
    const convertedPpt: MaterialDetail = {
      material: makeMaterial({
        id: "m_conv_ppt",
        kind: "ppt",
        title: "Legacy Deck.ppt",
        pageCount: 2,
        parseStatus: "ready",
        warnings: ["converted_from_legacy_ppt"],
      }),
      sections: [
        { id: "cp1", materialId: "m_conv_ppt", parentId: null, ord: 0, level: 1, title: "Slide 1", pageStart: 1, pageEnd: 1 },
      ],
      slideImages: [
        { page: 1, imagePath: "s1.png", notes: "Converted slide 1 note" },
        { page: 2, imagePath: "s2.png", notes: "Converted slide 2 note" },
      ],
      textContent: null,
    };
    const convertedDoc: MaterialDetail = {
      material: makeMaterial({
        id: "m_conv_doc",
        kind: "doc",
        title: "Legacy Handout.doc",
        pageCount: 1,
        parseStatus: "ready",
        warnings: ["converted_from_legacy_doc"],
      }),
      sections: [
        { id: "cd1", materialId: "m_conv_doc", parentId: null, ord: 0, level: 1, title: "Overview", pageStart: 1, pageEnd: 1 },
      ],
      slideImages: [],
      textContent: "# Overview\n\nConverted document text.",
    };
    const failedPpt: MaterialDetail = {
      material: makeMaterial({
        id: "m_fail_ppt",
        kind: "ppt",
        title: "Unconverted.ppt",
        pageCount: 1,
        parseStatus: "failed",
        warnings: [],
      }),
      sections: [],
      slideImages: [],
      textContent: null,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        if (id === "m_conv_ppt") return convertedPpt;
        if (id === "m_conv_doc") return convertedDoc;
        return failedPpt;
      }
      if (cmd === "material_read_slide_image") {
        const page = (args as { page: number }).page;
        return `data:image/png;base64,CONV_SLIDE_${page}`;
      }
      return undefined;
    });

    const { unmount: unmountPpt } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_conv_ppt",
      path: "/reader/:materialId",
    });
    await screen.findByTestId("slide-viewer");
    await waitFor(() =>
      expect(screen.getByTestId("slide-main-image")).toHaveAttribute(
        "src",
        "data:image/png;base64,CONV_SLIDE_1",
      ),
    );
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Converted slide 1 note");
    expect(screen.queryByTestId("legacy-format-guidance")).not.toBeInTheDocument();
    expect(screen.queryByTestId("material-failed-banner")).not.toBeInTheDocument();
    unmountPpt();

    const { unmount: unmountDoc } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_conv_doc",
      path: "/reader/:materialId",
    });
    const textReader = await screen.findByTestId("text-reader");
    expect(textReader).toHaveTextContent("Converted document text.");
    expect(screen.queryByTestId("legacy-format-guidance")).not.toBeInTheDocument();
    expect(screen.queryByTestId("material-failed-banner")).not.toBeInTheDocument();
    unmountDoc();

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_fail_ppt",
      path: "/reader/:materialId",
    });
    await screen.findByTestId("legacy-format-guidance");
    expect(screen.queryByTestId("slide-viewer")).not.toBeInTheDocument();
    expect(screen.queryByTestId("material-failed-banner")).not.toBeInTheDocument();
  });

  it("does not mount PdfViewer or call material_read_bytes when a PDF has parseStatus === 'failed'", async () => {
    const readBytesSpy = vi.fn(() => [37, 80, 68, 70]);
    const failedPdfDetail: MaterialDetail = {
      material: makeMaterial({
        id: "m_fail_pdf",
        kind: "pdf",
        title: "Broken.pdf",
        pageCount: 1,
        parseStatus: "failed",
        warnings: ["Corrupt PDF header"],
      }),
      sections: [],
      slideImages: [],
      textContent: null,
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return failedPdfDetail;
      if (cmd === "material_read_bytes") return readBytesSpy();
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_fail_pdf",
      path: "/reader/:materialId",
    });

    const failedBanner = await screen.findByTestId("material-failed-banner");
    expect(failedBanner).toHaveAttribute("role", "alert");
    expect(screen.queryByTestId("pdf-viewer")).not.toBeInTheDocument();
    expect(readBytesSpy).not.toHaveBeenCalled();
  });

  it("renders localized vision_failed reason in VisionSkippedBanner on partial vision failure", async () => {
    const partialVisionDetail: MaterialDetail = {
      material: makeMaterial({
        id: "m_partial_vis",
        kind: "md",
        title: "Partial Vision.md",
        pageCount: 2,
        visionUsed: true,
        visionSkippedReason: null,
        warnings: ["Vision enrichment failed for image: 500 Internal Server Error"],
      }),
      sections: [],
      slideImages: [],
      textContent: "# Partial\n\nBody text.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return partialVisionDetail;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_partial_vis",
      path: "/reader/:materialId",
    });

    const banner = await screen.findByTestId("vision-skipped-banner");
    expect(banner).toHaveTextContent("图像内容可能缺失");
    expect(banner).toHaveTextContent("图像理解调用失败，已降级为 OCR 与文本内容。");
    expect(screen.queryByTestId("extra-warnings-banner")).not.toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("vision-skipped-banner")).toHaveTextContent(
      "Vision analysis failed; fell back to OCR and text content.",
    );
    expect(screen.queryByTestId("extra-warnings-banner")).not.toBeInTheDocument();
  });

  it("maps partial image-read vision failures to VisionSkippedBanner without duplicating raw text", async () => {
    const readFailDetail: MaterialDetail = {
      material: makeMaterial({
        id: "m_img_read_fail",
        kind: "md",
        title: "Image Read Fail.md",
        pageCount: 1,
        visionUsed: true,
        visionSkippedReason: null,
        warnings: [
          "Vision enrichment failed to read image: entity not found",
          "Failed to read image /tmp/legacy.png: permission denied",
        ],
      }),
      sections: [],
      slideImages: [],
      textContent: "# Content\n\nOCR fallback.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return readFailDetail;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_img_read_fail",
      path: "/reader/:materialId",
    });

    const banner = await screen.findByTestId("vision-skipped-banner");
    expect(banner).toHaveTextContent("图像理解调用失败，已降级为 OCR 与文本内容。");
    expect(screen.queryByTestId("extra-warnings-banner")).not.toBeInTheDocument();
  });

  it("localizes known internal parser warning tokens bilingually while preserving unknown warnings", async () => {
    const warningsDetail: MaterialDetail = {
      material: makeMaterial({
        id: "m_local_warns",
        kind: "md",
        title: "Converted Warnings.md",
        pageCount: 1,
        warnings: [
          "converted_from_legacy_doc",
          "converted_from_legacy_ppt",
          "ppt_rendered_via_python_fallback",
          "ocr_skipped: RapidOCR missing",
          "Custom parser notice",
        ],
      }),
      sections: [],
      slideImages: [],
      textContent: "# Heading\n\nBody.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return warningsDetail;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_local_warns",
      path: "/reader/:materialId",
    });

    const extraZh = await screen.findByTestId("extra-warnings-banner");
    expect(extraZh).toHaveTextContent("已通过 LibreOffice 从旧版 .doc 格式转换");
    expect(extraZh).toHaveTextContent("已通过 LibreOffice 从旧版 .ppt 格式转换");
    expect(extraZh).toHaveTextContent("幻灯片预览已使用内置 Python 回退方案渲染");
    expect(extraZh).toHaveTextContent("部分页面已跳过 OCR 识别（RapidOCR missing）");
    expect(extraZh).toHaveTextContent("Custom parser notice");
    expect(extraZh).not.toHaveTextContent("converted_from_legacy_doc");
    expect(extraZh).not.toHaveTextContent("ppt_rendered_via_python_fallback");

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    const extraEn = screen.getByTestId("extra-warnings-banner");
    expect(extraEn).toHaveTextContent("Converted from legacy .doc format via LibreOffice");
    expect(extraEn).toHaveTextContent("Converted from legacy .ppt format via LibreOffice");
    expect(extraEn).toHaveTextContent("Slide previews rendered via built-in Python fallback");
    expect(extraEn).toHaveTextContent("OCR skipped for one or more pages (RapidOCR missing)");
    expect(extraEn).toHaveTextContent("Custom parser notice");
  });

  it("does not trigger VisionSkippedBanner on non-vision warnings containing the word 'vision'", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({
        id: "m_ocr_vis_word",
        kind: "md",
        title: "OCR Notice.md",
        pageCount: 1,
        visionUsed: false,
        visionSkippedReason: null,
        warnings: ["ocr_skipped: computer vision subsystem unavailable"],
      }),
      sections: [],
      slideImages: [],
      textContent: "# OCR Notice\n\nBody text.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return detail;
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_ocr_vis_word",
      path: "/reader/:materialId",
    });

    const extra = await screen.findByTestId("extra-warnings-banner");
    expect(extra).toHaveTextContent("computer vision subsystem unavailable");
    expect(screen.queryByTestId("vision-skipped-banner")).not.toBeInTheDocument();
  });

  it("renders localized messages for settings_error and db_lock_error in en-US and zh-CN", async () => {
    for (const reason of ["settings_error", "db_lock_error"] as const) {
      await act(async () => {
        await i18n.changeLanguage("zh-CN");
      });
      const detail: MaterialDetail = {
        material: makeMaterial({
          id: `m_${reason}`,
          kind: "md",
          title: `${reason}.md`,
          pageCount: 1,
          visionUsed: false,
          visionSkippedReason: reason,
          warnings: [],
        }),
        sections: [],
        slideImages: [],
        textContent: "# Body\n\nText.",
      };
      mockIPC((cmd) => {
        if (cmd === "material_get") return detail;
        return undefined;
      });

      const { unmount } = renderWithProviders(<MaterialReaderPage />, {
        route: `/reader/m_${reason}`,
        path: "/reader/:materialId",
      });

      const zhBanner = await screen.findByTestId("vision-skipped-banner");
      expect(zhBanner).not.toHaveTextContent(reason);

      await act(async () => {
        await i18n.changeLanguage("en-US");
      });
      const enBanner = screen.getByTestId("vision-skipped-banner");
      expect(enBanner).not.toHaveTextContent(reason);
      unmount();
    }
  });

  it("propagates material scopeKind/scopeId into SelectionActionMenu and guards __research_library__ (R2-03)", async () => {
    const startCalls: AgentSessionStartInput[] = [];
    const courseMat: MaterialDetail = {
      material: makeMaterial({
        id: "m_course_sel",
        courseId: "c_la_1",
        kind: "md",
        title: "Course Notes.md",
        pageCount: 1,
      }),
      sections: [],
      slideImages: [],
      textContent: "Eigenvalues solve the characteristic equation det(A - lambda I) = 0.",
    };
    const researchLibMat: MaterialDetail = {
      material: makeMaterial({
        id: "m_res_sel",
        courseId: "__research_library__",
        kind: "md",
        title: "Unlinked Research PDF.md",
        pageCount: 1,
      }),
      sections: [],
      slideImages: [],
      textContent: "Attention mechanisms weight token interactions across sequence length.",
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "m_res_sel" ? researchLibMat : courseMat;
      }
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return {
          session: {
            id: `sess_mr_${startCalls.length}`,
            title: "Socratic",
            scopeType: input.scopeKind ?? "global",
            scopeId: input.scopeId ?? null,
            materialId: input.scopeKind === "material" ? (input.scopeId ?? null) : null,
            kpId: null,
            mistakeId: null,
            artifactId: null,
            providerId: null,
            modelId: null,
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          },
          agentId: "socratic-coach",
          agentName: "苏格拉底引导教练",
          messages: [],
          phase: "diagnose",
          phaseTitle: "定位知识断点",
          hintLevel: 0,
          maxHintLevel: 4,
          turnCount: 0,
          completed: false,
          revealUnlocked: false,
          canUnlockReveal: false,
          toolEvents: [],
          summary: null,
          mistakeId: null,
          flawedRule: null,
          invariantRule: null,
          mistakeResolved: false,
          verifiedByAttemptId: null,
          defenseMode: false,
        };
      }
      return undefined;
    });

    const selectFirstText = (container: HTMLElement) => {
      const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode()!;
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, 16);
      range.getBoundingClientRect = () =>
        ({
          top: 100,
          left: 120,
          bottom: 120,
          right: 220,
          width: 100,
          height: 20,
          x: 120,
          y: 100,
          toJSON: () => ({}),
        }) as DOMRect;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(container);
    };

    const first = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_course_sel",
      path: "/reader/:materialId",
    });
    const reader1 = await screen.findByTestId("text-reader");
    selectFirstText(reader1);
    fireEvent.click(await screen.findByTestId("selection-action-socratic-walkthrough"));
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].scopeKind).toBe("material");
    expect(startCalls[0].scopeId).toBe("m_course_sel");
    first.unmount();

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_res_sel",
      path: "/reader/:materialId",
    });
    const reader2 = await screen.findByTestId("text-reader");
    selectFirstText(reader2);
    fireEvent.click(await screen.findByTestId("selection-action-socratic-walkthrough"));
    await waitFor(() => expect(startCalls).toHaveLength(2));
    expect(startCalls[1].scopeKind).toBe("global");
    expect(startCalls[1].scopeId).toBeNull();
  });
});
