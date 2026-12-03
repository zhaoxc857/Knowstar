import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Route, useLocation } from "react-router";
import type { Material, MaterialDetail, ResolvedChunk, SearchHit } from "@/lib/ipc";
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

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: vi.fn(() => ({
    promise: Promise.resolve({
      numPages: 6,
      getPage: mockGetPage,
      cleanup: vi.fn(async () => {}),
    }),
    destroy: vi.fn(async () => {}),
  })),
}));

function makeMaterial(overrides: Partial<Material> = {}): Material {
  return {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Linear Algebra",
    filePath: "/docs/la.pdf",
    sha256: "abc",
    pageCount: 6,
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

describe("Reader Citation Jump & Highlighting", () => {
  beforeEach(() => {
    mockRender.mockClear();
    mockGetPage.mockClear();
  });

  afterEach(() => {
    clearMocks();
  });

  it("resolves ?chunkId=..., renders PDF-point bbox highlight scaling with zoom, and clears on close", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m1", kind: "pdf", pageCount: 6 }),
      sections: [
        { id: "s4", materialId: "m1", parentId: null, ord: 0, level: 1, title: "Chapter 4: Determinants", pageStart: 4, pageEnd: 6 },
      ],
      slideImages: [],
      textContent: null,
    };
    const resolved: ResolvedChunk = {
      chunkId: "ck_pdf_4",
      materialId: "m1",
      materialTitle: "Linear Algebra",
      sectionId: "s4",
      sectionTitle: "Chapter 4: Determinants",
      pageStart: 4,
      pageEnd: 4,
      bboxJson: JSON.stringify([{ page: 4, bbox: [60, 80, 300, 160] }]),
      snippet: "The determinant of an upper triangular matrix is the product of diagonal entries.",
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "chunks_resolve") {
        const { chunkIds } = args as { chunkIds: string[] };
        return chunkIds.includes("ck_pdf_4") ? [resolved] : [];
      }
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m1?chunkId=ck_pdf_4",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("pdf-viewer");
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(4));

    const banner = await screen.findByTestId("active-citation-banner");
    expect(banner).toHaveTextContent("Chapter 4: Determinants");
    expect(banner).toHaveTextContent(resolved.snippet);

    const box = await screen.findByTestId("pdf-bbox-highlight");
    expect(box).toHaveStyle({ left: "60px", top: "80px", width: "240px", height: "80px" });

    // Zoom in to 125% -> box scales by 1.25x
    fireEvent.click(screen.getByLabelText("放大"));
    await waitFor(() =>
      expect(screen.getByTestId("pdf-bbox-highlight")).toHaveStyle({
        left: "75px",
        top: "100px",
        width: "300px",
        height: "100px",
      }),
    );

    // Clear citation removes banner and bbox overlay
    fireEvent.click(screen.getByLabelText("关闭"));
    await waitFor(() =>
      expect(screen.queryByTestId("active-citation-banner")).not.toBeInTheDocument(),
    );
    expect(screen.queryByTestId("pdf-bbox-highlight")).not.toBeInTheDocument();
  });

  it("supports normalized [0..1] bbox_json and safely ignores malformed/null bbox_json", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_norm", kind: "pdf", pageCount: 3 }),
      sections: [],
      slideImages: [],
      textContent: null,
    };
    const normalizedChunk: ResolvedChunk = {
      chunkId: "ck_norm",
      materialId: "m_norm",
      materialTitle: "Linear Algebra",
      sectionId: "s1",
      sectionTitle: "Normalized Section",
      pageStart: 2,
      pageEnd: 2,
      bboxJson: JSON.stringify([0.1, 0.2, 0.5, 0.4]),
      snippet: "Normalized coordinates box",
    };
    const badBboxChunk: ResolvedChunk = {
      ...normalizedChunk,
      chunkId: "ck_bad",
      bboxJson: "{not valid json",
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "chunks_resolve") {
        const { chunkIds } = args as { chunkIds: string[] };
        if (chunkIds.includes("ck_norm")) return [normalizedChunk];
        if (chunkIds.includes("ck_bad")) return [badBboxChunk];
        return [];
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_norm?page=2&chunkId=ck_norm",
      path: "/reader/:materialId",
    });

    const box = await screen.findByTestId("pdf-bbox-highlight");
    expect(box).toHaveStyle({ left: "60px", top: "160px", width: "240px", height: "160px" });
    unmount();

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_norm?page=2&chunkId=ck_bad",
      path: "/reader/:materialId",
    });
    await screen.findByTestId("active-citation-banner");
    expect(screen.queryByTestId("pdf-bbox-highlight")).not.toBeInTheDocument();
  });

  it("shows non-fatal missing-citation-banner when ?chunkId= fails to resolve", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_miss", kind: "md", pageCount: 2 }),
      sections: [],
      slideImages: [],
      textContent: "# Intro\n\nBody text.",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return detail;
      if (cmd === "chunks_resolve") return [];
      return undefined;
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_miss?page=1&chunkId=ck_deleted",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("text-reader");
    expect(await screen.findByTestId("missing-citation-banner")).toHaveTextContent(
      "该引用对应的原文片段已不存在或资料已删除。",
    );
  });

  it("highlights citation in TextReader and SlideViewer on ?chunkId= jump", async () => {
    const txtDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_txt", kind: "txt", pageCount: 1 }),
      sections: [],
      slideImages: [],
      textContent: "First line.\nEigenvalues determine matrix stability.\nLast line.",
    };
    const pptDetail: MaterialDetail = {
      material: makeMaterial({ id: "m_ppt", kind: "pptx", pageCount: 2 }),
      sections: [],
      slideImages: [
        { page: 1, imagePath: "s1.png", notes: "Intro" },
        { page: 2, imagePath: "s2.png", notes: "Spectral theorem" },
      ],
      textContent: null,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "m_txt" ? txtDetail : pptDetail;
      }
      if (cmd === "material_read_slide_image") {
        const { page } = args as { page: number };
        return `data:image/png;base64,SLIDE_${page}`;
      }
      if (cmd === "chunks_resolve") {
        const { chunkIds } = args as { chunkIds: string[] };
        if (chunkIds.includes("ck_txt")) {
          return [
            {
              chunkId: "ck_txt",
              materialId: "m_txt",
              materialTitle: "Notes.txt",
              sectionId: "",
              sectionTitle: "Body",
              pageStart: 1,
              pageEnd: 1,
              bboxJson: null,
              snippet: "Eigenvalues determine matrix stability.",
            },
          ];
        }
        if (chunkIds.includes("ck_ppt")) {
          return [
            {
              chunkId: "ck_ppt",
              materialId: "m_ppt",
              materialTitle: "Slides.pptx",
              sectionId: "",
              sectionTitle: "Slide 2",
              pageStart: 2,
              pageEnd: 2,
              bboxJson: JSON.stringify([{ page: 2, bbox: [0.1, 0.2, 0.6, 0.5] }]),
              snippet: "Symmetric matrices are orthogonally diagonalizable.",
            },
          ];
        }
        return [];
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_txt?chunkId=ck_txt",
      path: "/reader/:materialId",
    });

    const textHighlight = await screen.findByTestId("text-citation-highlight");
    expect(textHighlight).toHaveTextContent("Eigenvalues determine matrix stability.");
    unmount();

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_ppt?chunkId=ck_ppt",
      path: "/reader/:materialId",
    });

    const slideHighlight = await screen.findByTestId("slide-citation-highlight");
    expect(slideHighlight).toHaveTextContent("Symmetric matrices are orthogonally diagonalizable.");
    expect(await screen.findByTestId("slide-bbox-layer")).toBeInTheDocument();
  });

  it("updates URL ?chunkId= when clicking a SearchHit while a previous ?chunkId= is present", async () => {
    function LocationSpy() {
      const loc = useLocation();
      return <div data-testid="reader-loc-search">{loc.search}</div>;
    }

    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m1", kind: "pdf", pageCount: 6 }),
      sections: [
        { id: "s2", materialId: "m1", parentId: null, ord: 0, level: 1, title: "New Sec", pageStart: 2, pageEnd: 3 },
        { id: "s4", materialId: "m1", parentId: null, ord: 1, level: 1, title: "Old Sec", pageStart: 4, pageEnd: 5 },
      ],
      slideImages: [],
      textContent: null,
    };
    const oldChunk: ResolvedChunk = {
      chunkId: "ck_old",
      materialId: "m1",
      materialTitle: "Linear Algebra",
      sectionId: "s4",
      sectionTitle: "Old Sec",
      pageStart: 4,
      pageEnd: 4,
      bboxJson: null,
      snippet: "Old chunk snippet",
    };
    const newHit: SearchHit = {
      chunkId: "ck_new_hit",
      materialId: "m1",
      materialTitle: "Linear Algebra",
      courseId: "c1",
      sectionId: "s2",
      sectionTitle: "New Sec",
      pageStart: 2,
      pageEnd: 2,
      bboxJson: null,
      snippet: "New search hit snippet",
      score: 0.96,
    };

    mockIPC((cmd, args) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "chunks_resolve") {
        const { chunkIds } = args as { chunkIds: string[] };
        return chunkIds.includes("ck_old") ? [oldChunk] : [];
      }
      if (cmd === "rag_search") return [newHit];
      return undefined;
    });

    renderWithProviders(
      <>
        <LocationSpy />
        <MaterialReaderPage />
      </>,
      {
        route: "/reader/m1?page=4&chunkId=ck_old",
        path: "/reader/:materialId",
      },
    );

    await screen.findByTestId("pdf-viewer");
    expect(await screen.findByTestId("active-citation-banner")).toHaveTextContent("Old Sec");

    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "New" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);

    fireEvent.click(await screen.findByText("New search hit snippet"));
    await waitFor(() =>
      expect(screen.getByTestId("active-citation-banner")).toHaveTextContent("New Sec"),
    );

    const search = screen.getByTestId("reader-loc-search").textContent ?? "";
    expect(search).toContain("page=2");
    expect(search).toContain("chunkId=ck_new_hit");
    expect(search).not.toContain("ck_old");
  });

  it("navigates back safely to course/files/home fallback when history stack is empty", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_standalone", courseId: "c_imp", kind: "txt" }),
      sections: [],
      slideImages: [],
      textContent: "Standalone content",
    };

    mockIPC((cmd) => {
      if (cmd === "material_get") return detail;
      if (cmd === "course_list") return [{ id: "c_other", title: "Other", description: null, isImplicit: false, materialCount: 0, createdAt: 1, updatedAt: 1 }];
      return undefined;
    });

    const { unmount } = renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_standalone",
      path: "/reader/:materialId",
      extraRoutes: [
        <Route key="files" path="/files" element={<div data-testid="fallback-files">Files</div>} />,
      ],
    });

    await screen.findByTestId("text-reader");
    await waitFor(() => expect(screen.getByRole("button", { name: "返回" })).toBeInTheDocument());
    // Wait a tick for coursesQuery to settle before clicking Back
    await new Promise((r) => setTimeout(r, 20));
    fireEvent.click(screen.getByRole("button", { name: "返回" }));
    expect(await screen.findByTestId("fallback-files")).toBeInTheDocument();
    unmount();

    // Error view also provides a safe back button falling back to /
    mockIPC((cmd) => {
      if (cmd === "material_get") throw { code: "material_not_found", message: "missing" };
      return undefined;
    });
    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/missing",
      path: "/reader/:materialId",
      extraRoutes: [
        <Route key="home" path="/" element={<div data-testid="fallback-home">Home</div>} />,
      ],
    });
    fireEvent.click(await screen.findByRole("button", { name: "返回" }));
    expect(await screen.findByTestId("fallback-home")).toBeInTheDocument();
  });
});
