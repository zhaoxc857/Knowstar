import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Route, useNavigate } from "react-router";
import i18n from "@/i18n";
import type { AgentSessionStartInput } from "@/lib/agentIpc";
import type { Material, MaterialDetail, SearchHit } from "@/lib/ipc";
import type {
  MaterialAnnotation,
  MaterialAnnotationCreateInput,
  MaterialAnnotationUpdateInput,
} from "@/lib/materialAnnotationsIpc";
import { loadPdfDocument } from "@/lib/pdf";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { MaterialReaderPage } from "./MaterialReaderPage";
import { api } from "@/lib/ipc";
import source from "@/lib/review-fixtures/source.json";
import prepare from "@/lib/review-fixtures/prepare.json";
import { decodeApplyResult, decodePrepareQuote, decodeSourceList } from "@/lib/reviewIpc";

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
    localStorage.removeItem("knowstar.panel.reader.search");
    localStorage.removeItem("knowstar.panel.reader.outline");
    vi.restoreAllMocks();
    clearMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  const request = { items: [{ ...prepare.request.items[0], pages: [] }] };
  const quote = decodePrepareQuote({ ...prepare.quote, lines: [prepare.quote.lines[0]] }, request);
  const response = decodeApplyResult({ items: [prepare.result.items[0]] });

  function renderOutlineReader(current = () => source[0]) {
    const commands: string[] = [];
    const { materialId: id, pageCount } = current();
    mockIPC((cmd) => {
      commands.push(cmd);
      if (cmd === "material_get")
        return {
          material: makeMaterial({ id, kind: "txt", pageCount }),
          sections: [],
          slideImages: [],
          textContent: "sample",
        };
      if (cmd === "review_source_list") return [current()];
      return [];
    });
    const estimate = vi.spyOn(api, "reviewPrepareEstimate").mockResolvedValue(quote);
    const apply = vi.spyOn(api, "reviewPrepareApply").mockResolvedValue(response);
    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/" + id,
      path: "/reader/:materialId",
    });
    return { commands, estimate, apply };
  }

  it("quotes only the outline in the sidebar, locks reindex during apply and navigates the refreshed outline", async () => {
    let row = source[0];
    const { commands, estimate, apply } = renderOutlineReader(() => row);
    let finish!: (result: typeof response) => void;
    apply.mockImplementation(() => new Promise((resolve) => (finish = resolve)));
    fireEvent.click(await screen.findByTestId("ai-outline-button"));
    const sidebar = within(screen.getByTestId("outline-sidebar"));
    expect(await sidebar.findByTestId("review-model-select")).toBeInTheDocument();
    expect(screen.queryByTestId("review-prepare-all-pages")).toBeNull();
    expect(screen.queryByTestId("review-prepare-outline-alpha")).toBeNull();
    const confirm = sidebar.getByTestId("outline-confirm");
    expect(confirm).toBeDisabled();
    await sidebar.findByText(i18n.t("generate.estimateCostCny", { cost: "¥0.0200" }));
    expect(confirm).toBeEnabled();
    expect(commands).not.toContain("material_generate_outline");
    expect(estimate).toHaveBeenCalledWith(request);
    expect(apply).not.toHaveBeenCalled();
    fireEvent.click(confirm);
    await waitFor(() => expect(apply).toHaveBeenCalledOnce());
    expect(apply).toHaveBeenCalledWith(prepare.apply);
    expect(sidebar.getByTestId("ai-outline-button")).toBeDisabled();
    expect(sidebar.getByTestId("ai-outline-button")).toHaveTextContent(i18n.t("reader.aiOutlineGenerating"));
    const reindex = screen.getByRole("button", { name: i18n.t("reader.reindex") });
    expect(reindex).toBeDisabled();
    fireEvent.click(reindex);
    expect(commands).not.toContain("material_reindex");
    row = {
      ...row,
      revision: "a2",
      chapters: [{ ...row.chapters[0], title: "Refined chapter", origin: "ai" }],
    };
    await act(async () => finish(response));
    await waitFor(() => expect(reindex).toBeEnabled());
    expect(commands.filter((cmd) => cmd === "material_get").length).toBeGreaterThan(1);
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    fireEvent.click(sidebar.getByRole("button", { name: /Refined chapter.*8–10/ }));
    expect(useTutorDrawerStore.getState().readerContext).toMatchObject({ page: 8, sectionTitle: "Refined chapter" });
  });

  it("uses an existing AI outline on open and maps physical ranges around hidden slides without quoting", async () => {
    const { estimate } = renderOutlineReader(() => ({
      ...source[1],
      chapters: [
        { id: "a", title: "Hidden", startPage: 2, endPage: 2, origin: "ai" },
        { id: "b", title: "Visible", startPage: 2, endPage: 4, origin: "ai" },
      ],
    }));
    const visible = await screen.findByRole("button", { name: /Visible.*2–3/ });
    expect(screen.queryByText("Hidden")).toBeNull();
    fireEvent.click(visible);
    expect(useTutorDrawerStore.getState().readerContext?.page).toBe(2);
    expect(estimate).not.toHaveBeenCalled();
  });

  it("retries only the read if refreshing an already generated outline failed", async () => {
    const original = { ...source[0].chapters[0], origin: "ai", title: "First outline" };
    const existing = { ...source[0], chapters: [original] };
    const refreshed = { ...existing, revision: "a2", chapters: [{ ...original, title: "Updated outline" }] };
    vi.spyOn(api, "reviewSourceList")
      .mockResolvedValueOnce(decodeSourceList([existing]))
      .mockRejectedValueOnce({ code: "unknown", message: "" })
      .mockResolvedValue(decodeSourceList([refreshed]));
    const { estimate, apply } = renderOutlineReader();
    const sidebar = within(await screen.findByTestId("outline-sidebar"));
    await sidebar.findByText("First outline");
    fireEvent.click(sidebar.getByTestId("ai-outline-button"));
    await waitFor(() => expect(sidebar.getByTestId("outline-confirm")).toBeEnabled());
    fireEvent.click(sidebar.getByTestId("outline-confirm"));
    await sidebar.findByText(i18n.t("reader.aiOutlineRefresh"));
    expect(sidebar.getByText("First outline")).toBeVisible();
    fireEvent.click(sidebar.getByTestId("ai-outline-button"));
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("common.retry") }));
    await sidebar.findByText("Updated outline");
    expect(sidebar.queryByTestId("outline-confirm")).toBeNull();
    expect(apply).toHaveBeenCalledOnce();
    expect(estimate).toHaveBeenCalledOnce();
  });

  it("discards a cancelled quote, re-estimates the chosen model and rejects a different target", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([{
      id: "local-mock", name: "Local", kind: "local", baseUrl: "http://localhost", hasKey: false,
      models: [{ id: "other", caps: { vision: false, json: true, tools: true, reasoning: false } }],
    }]);
    const { estimate, apply } = renderOutlineReader();
    let late!: (result: typeof quote) => void;
    estimate.mockImplementationOnce(() => new Promise((resolve) => (late = resolve)));
    const button = await screen.findByTestId("ai-outline-button");
    fireEvent.click(button);
    await waitFor(() => expect(estimate).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: i18n.t("common.cancel") }));
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    expect(apply).not.toHaveBeenCalled();
    fireEvent.click(button);
    await waitFor(() => expect(screen.getByTestId("outline-confirm")).toBeEnabled());
    await act(async () => late({ ...quote, lines: [{ ...quote.lines[0], costCny: 42 }] }));
    expect(screen.getByText(i18n.t("generate.estimateCostCny", { cost: "¥0.0200" }))).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("review-model-select"), {
      target: { value: JSON.stringify(["local-mock", "other"]) },
    });
    expect(screen.getByTestId("outline-confirm")).toBeDisabled();
    await screen.findByText(i18n.t("errors.review_quote_stale"));
    expect(estimate).toHaveBeenLastCalledWith({
      ...request, modelOverride: { providerId: "local-mock", model: "other" },
    });
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    expect(apply).not.toHaveBeenCalled();
    estimate.mockResolvedValue({
      quoteId: "q2", digest: "d2",
      lines: [{ ...quote.lines[0], costCny: null, targets: [{ providerId: "local-mock", modelId: "other" }] }],
    });
    fireEvent.click(screen.getByRole("button", { name: i18n.t("review.v1.retry") }));
    await screen.findByText(i18n.t("review.v1.unknown"));
    fireEvent.click(screen.getByTestId("outline-confirm"));
    await waitFor(() => expect(apply).toHaveBeenCalledWith({ quoteId: "q2", digest: "d2" }));
    expect(apply).toHaveBeenCalledOnce();
  });

  it.each([
    [prepare.result.items[1], "review_output_invalid"],
    [{ ...prepare.result.items[0], status: "failed", code: "review_prepare_interrupted" }, "review_prepare_interrupted"],
  ] as const)("reports invalid or failed receipts without replaying the request (%s)", async (item, error) => {
    const { apply } = renderOutlineReader();
    apply.mockResolvedValue(decodeApplyResult({ items: [item] }));
    fireEvent.click(await screen.findByTestId("ai-outline-button"));
    const confirm = await screen.findByTestId("outline-confirm");
    await waitFor(() => expect(confirm).toBeEnabled());
    fireEvent.click(confirm);
    await screen.findByText(i18n.t("errors." + error));
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    expect(apply).toHaveBeenCalledOnce();
  });

  it("offers a separate local index repair on a legacy PDF without changing its existing outline or starting AI", async () => {
    const calls: string[] = [];
    const original = { id: "s", materialId: "alpha", title: "Original section", parentId: null, ord: 0,
      level: 1, pageStart: 1, pageEnd: 5 };
    const material = makeMaterial({ id: "alpha", sha256: "f".repeat(64) });
    const legacy = { materialId: "alpha", title: material.title, revision: "", pageCount: 0, pages: [], chapters: [] };
    const indexed = { ...source[0], pageCount: 5, pages: source[0].pages.slice(0, 5), chapters: [] };
    let current: unknown = legacy;
    mockIPC((cmd) => {
      calls.push(cmd);
      if (cmd === "material_get") return { material, sections: [original], slideImages: [] };
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "review_source_list") return [current];
      return [];
    });
    const repair = vi.spyOn(api, "materialRepairReviewSource")
      .mockRejectedValueOnce({ code: "file_not_found", message: "" })
      .mockImplementationOnce(async () => { current = indexed; });
    const estimate = vi.spyOn(api, "reviewPrepareEstimate").mockResolvedValue(quote);
    const apply = vi.spyOn(api, "reviewPrepareApply").mockResolvedValue(response);
    renderWithProviders(<MaterialReaderPage />, { route: "/reader/alpha", path: "/reader/:materialId" });

    const sidebar = within(await screen.findByTestId("outline-sidebar"));
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("reader.aiOutlineGenerate") }));
    const index = await sidebar.findByTestId("outline-repair");
    expect(repair).not.toHaveBeenCalled();
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(index);
    await sidebar.findByText(i18n.t("errors.file_not_found"));
    expect(repair).toHaveBeenCalledWith({ id: material.id, sha256: material.sha256 });
    expect(sidebar.getByText(original.title)).toBeVisible();
    fireEvent.click(sidebar.getByTestId("outline-repair"));
    await waitFor(() => expect(sidebar.getByTestId("outline-confirm")).toBeEnabled());
    expect(estimate).toHaveBeenCalledWith(request);
    expect(apply).not.toHaveBeenCalled();
    expect(calls).not.toContain("material_reindex");
    expect(calls).not.toContain("material_generate_outline");
    expect(sidebar.getByText(original.title)).toBeVisible();
    current = {
      ...indexed, revision: "a2",
      chapters: [{ id: "ai1", origin: "ai", title: "Generated chapter", startPage: 1, endPage: 5 }],
    };
    fireEvent.click(sidebar.getByTestId("outline-confirm"));
    expect(await sidebar.findByText("Generated chapter")).toBeVisible();
    expect(apply).toHaveBeenCalledOnce();
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("reader.aiOutlineOriginal") }));
    expect(sidebar.getByText(original.title)).toBeVisible();
  });

  it("keeps a retryable AI action on a failed source read and lets the reader switch between AI and hand-written chapters", async () => {
    const row = {
      ...source[0],
      chapters: [
        { ...source[0].chapters[0], origin: "ai", title: "Existing AI" },
        { ...source[0].chapters[0], id: "manual", origin: "manual", title: "Hand-written" },
      ],
    };
    vi.spyOn(api, "reviewSourceList").mockRejectedValueOnce({ code: "review_source_stale", message: "" })
      .mockImplementation(async () => decodeSourceList([row]));
    const { estimate, apply } = renderOutlineReader(() => row);
    const sidebar = within(await screen.findByTestId("outline-sidebar"));
    fireEvent.click(sidebar.getByTestId("ai-outline-button"));
    await sidebar.findByText(i18n.t("errors.review_source_stale"));
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("common.retry") }));
    await sidebar.findByText("Existing AI");
    expect(sidebar.getByTestId("ai-outline-button")).toHaveTextContent(i18n.t("reader.aiOutlineRegenerate"));
    expect(sidebar.getByText(i18n.t("reader.aiOutlineReplace"))).toBeVisible();
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("common.cancel") }));
    fireEvent.click(sidebar.getByRole("button", { name: i18n.t("reader.aiOutlineManual") }));
    fireEvent.click(sidebar.getByText("Hand-written"));
    expect(useTutorDrawerStore.getState().readerContext?.sectionTitle).toBe("Hand-written");
    expect(apply).not.toHaveBeenCalled();
  });

  it("explains a missing page index on unsupported legacy text without starting a futile rebuild", async () => {
    const calls: string[] = [];
    mockIPC(cmd => {
      calls.push(cmd);
      if (cmd === "material_get") return { material: makeMaterial({ kind: "txt" }), sections: [], slideImages: [], textContent: "sample" };
      if (cmd === "review_source_list") return [{ materialId: "m1", title: "Old", revision: "", pageCount: 0, pages: [], chapters: [] }];
      return [];
    });
    renderWithProviders(<MaterialReaderPage />, { route: "/reader/m1", path: "/reader/:materialId" });
    fireEvent.click(await screen.findByTestId("ai-outline-button"));
    await screen.findByText(i18n.t("reader.aiOutlineUnsupported"));
    expect(screen.queryByTestId("outline-repair")).toBeNull();
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    expect(calls).not.toContain("review_prepare_estimate");
    fireEvent.click(screen.getByRole("button", { name: i18n.t("reader.reindex") }));
    await waitFor(() => expect(calls).toContain("material_reindex"));
  });

  it("reserves space for text and switches between docked and temporary panels as the reader resizes", async () => {
    let resize!: (width: number) => void;
    vi.stubGlobal("ResizeObserver", class {
      constructor(private readonly onResize: ResizeObserverCallback) {}
      observe(element: HTMLElement) {
        if (!element.classList.contains("@container/reader")) return;
        resize = (width) => this.onResize(
          [{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver,
        );
      }
      disconnect() {}
    });
    try {
      mockIPC((cmd) => cmd === "material_get" ? {
        material: makeMaterial({ kind: "txt" }), sections: [], slideImages: [], textContent: "Chapter",
      } : []);
      renderWithProviders(<MaterialReaderPage />, { route: "/reader/m1", path: "/reader/:materialId" });
      const reader = await screen.findByTestId("material-reader-page");
      const outline = screen.getByTestId("reader-toggle-outline");
      const search = screen.getByTestId("reader-toggle-search");
      act(() => resize(1100));
      expect(reader).toHaveAttribute("data-layout", "wide");
      expect(search).toHaveAttribute("aria-pressed", "false");
      fireEvent.click(search);
      expect(localStorage.getItem("knowstar.panel.reader.search")).toBe("1");
      expect(search).toHaveAttribute("aria-pressed", "true");
      act(() => resize(800));
      expect(outline).toHaveAttribute("aria-pressed", "true");
      expect(search).toHaveAttribute("aria-pressed", "false");
      fireEvent.click(search);
      expect(outline).toHaveAttribute("aria-pressed", "false");
      expect(search).toHaveAttribute("aria-pressed", "true");
      act(() => resize(540));
      expect(reader).toHaveAttribute("data-layout", "overlay");
      expect(screen.queryByTestId("reader-panel-backdrop")).toBeNull();
      fireEvent.click(outline);
      expect(screen.getByTestId("reader-region")).toHaveAttribute("inert");
      fireEvent.keyDown(window, { key: "Escape" });
      expect(screen.getByTestId("reader-region")).not.toHaveAttribute("inert");
      act(() => resize(1100));
      expect(search).toHaveAttribute("aria-pressed", "true");
      expect(outline).toHaveAttribute("aria-pressed", "true");
    } finally {
      vi.unstubAllGlobals();
    }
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
    fireEvent.click(screen.getByTestId("reader-toggle-search"));
    expect(screen.getByTestId("reader-toggle-search")).toHaveAttribute("aria-pressed", "true");
    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "Matrix" } });
    fireEvent.click(screen.getByTestId("reader-toggle-search"));
    fireEvent.click(screen.getByTestId("reader-toggle-search"));
    expect(screen.getByPlaceholderText(/输入关键词/)).toHaveValue("Matrix");
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);

    const hitBtn = await screen.findByText("Matrix multiplication is associative.");
    fireEvent.click(hitBtn);
    await screen.findByTestId("active-citation-banner");
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(4));
  });

  it("uses the current material when the top bar opens before the reader finishes loading", async () => {
    let resolve!: (detail: MaterialDetail) => void;
    const pending = new Promise<MaterialDetail>(done => { resolve = done; });
    mockIPC(cmd => cmd === "material_get" ? pending : []);
    const store = useTutorDrawerStore;
    const previous = store.getState();
    try {
      previous.openTutor({ scopeType: "course", scopeId: "other" }, { sessionId: "other-chat" });
      const { unmount } = renderWithProviders(<MaterialReaderPage />, {
        route: "/reader/m1?page=3", path: "/reader/:materialId",
      });
      expect(store.getState().context.scopeType).toBe("course");
      expect(store.getState().selectedSessionId).toBe("other-chat");
      act(() => {
        previous.closeTutor();
        previous.toggleTutor();
      });
      expect(store.getState().context).toMatchObject({ scopeType: "material", materialId: "m1", page: 3 });
      expect(store.getState().selectedSessionId).toBeNull();
      resolve({
        material: makeMaterial({ kind: "txt" }), sections: [], slideImages: [], textContent: "Text",
      });
      await screen.findByTestId("material-reader-page");
      expect(store.getState().context).toMatchObject({ page: 3, label: "Linear Algebra Notes" });
      unmount();
      expect(store.getState().readerContext).toBeNull();
    } finally {
      store.setState(previous);
    }
  });

  it.each([
    { scenario: "immediately after a page jump", clientHeight: 900, scrollTop: 1680, expectedPage: 4 },
    { scenario: "at the bottom of a landscape deck", clientHeight: 900, scrollTop: 1900, expectedPage: 5 },
    { scenario: "back to the top when zoomed out", clientHeight: 1750, scrollTop: 0, expectedPage: 1 },
  ])("tracks PDF scrolling $scenario", async ({ clientHeight, scrollTop, expectedPage }) => {
    mockIPC((cmd) => {
      if (cmd === "material_get") {
        return { material: makeMaterial(), sections: [], textContent: null, slideImages: [] };
      }
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      return [];
    });
    renderWithProviders(<MaterialReaderPage />, { route: "/reader/m1", path: "/reader/:materialId" });
    await screen.findByTestId("pdf-canvas");
    const scroll = screen.getByTestId("pdf-scroll-container");
    Object.defineProperties(scroll, {
      clientHeight: { value: clientHeight },
      scrollHeight: { value: 2800 },
    });
    for (let page = 1; page <= 5; page++) {
      const wrapper = screen.getByTestId(`pdf-page-${page}`);
      Object.defineProperties(wrapper, {
        offsetTop: { value: (page - 1) * 560 },
        offsetHeight: { value: 540 },
      });
      wrapper.scrollIntoView = () => { scroll.scrollTop = wrapper.offsetTop; };
    }
    const pageInput = screen.getByLabelText("跳转到页");
    fireEvent.click(screen.getByLabelText("下一页"));
    expect(pageInput).toHaveValue(2);
    expect(scroll.scrollTop).toBe(560);
    fireEvent.scroll(scroll);
    expect(pageInput).toHaveValue(2);
    fireEvent.scroll(scroll, { target: { scrollTop } });
    expect(pageInput).toHaveValue(expectedPage);
    expect(useTutorDrawerStore.getState().readerContext?.page).toBe(expectedPage);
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

    fireEvent.click(screen.getByTestId("reader-toggle-search"));
    expect(screen.getByTestId("reader-toggle-search")).toHaveAttribute("aria-pressed", "true");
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
    expect(childPill).toHaveAttribute("aria-pressed", "true");
    expect(parentPill).toHaveAttribute("aria-pressed", "false");

    scrollSpy.mockClear();
    fireEvent.click(screen.getByTestId("reader-toggle-search"));
    expect(screen.getByTestId("reader-toggle-search")).toHaveAttribute("aria-pressed", "true");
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

  it("propagates material scopeKind/scopeId into SelectionActionMenu", async () => {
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
    mockIPC((cmd, args) => {
      if (cmd === "material_get") {
        return courseMat;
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
  });

  it("supports persistent PDF bookmarks, multi-color highlights, AnnotationsSidebar CRUD, Flashcard, and Tutor send", async () => {
    const detail: MaterialDetail = {
      material: makeMaterial({ id: "m_ann", kind: "pdf", title: "Quantum Mechanics.pdf", pageCount: 5 }),
      sections: [
        { id: "s1", materialId: "m_ann", parentId: null, ord: 0, level: 1, title: "Wave Mechanics", pageStart: 1, pageEnd: 5 },
      ],
      slideImages: [],
      textContent: null,
    };

    let annotationsStore: MaterialAnnotation[] = [
      {
        id: "ann_existing",
        materialId: "m_ann",
        page: 2,
        kind: "highlight",
        color: "emerald",
        quoteText: "Schrodinger equation governs state evolution.",
        noteText: "Key postulate",
        rectsJson: JSON.stringify([{ x: 0.1, y: 0.2, width: 0.4, height: 0.04 }]),
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    let nextId = 1;

    mockIPC((cmd, args) => {
      if (cmd === "material_get") return detail;
      if (cmd === "material_read_bytes") return [37, 80, 68, 70];
      if (cmd === "course_list") {
        return [
          {
            id: "c1",
            title: "Physics",
            description: null,
            isImplicit: false,
            materialCount: 1,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_annotations_list") {
        return [...annotationsStore];
      }
      if (cmd === "material_annotation_create") {
        const input = (args as { input: MaterialAnnotationCreateInput }).input;
        const created: MaterialAnnotation = {
          id: `ann_new_${nextId++}`,
          materialId: input.materialId,
          page: input.page,
          kind: input.kind,
          color: input.color ?? "amber",
          quoteText: input.quoteText ?? "",
          noteText: input.noteText ?? "",
          rectsJson: input.rectsJson ?? null,
          createdAt: 2000 + nextId,
          updatedAt: 2000 + nextId,
        };
        annotationsStore = [...annotationsStore, created];
        return created;
      }
      if (cmd === "material_annotation_update") {
        const input = (args as { input: MaterialAnnotationUpdateInput }).input;
        annotationsStore = annotationsStore.map((a) =>
          a.id === input.id
            ? {
                ...a,
                color: input.color ?? a.color,
                noteText: input.noteText ?? a.noteText,
                updatedAt: a.updatedAt + 100,
              }
            : a,
        );
        return annotationsStore.find((a) => a.id === input.id);
      }
      if (cmd === "material_annotation_delete") {
        const { id } = args as { id: string };
        annotationsStore = annotationsStore.filter((a) => a.id !== id);
        return true;
      }
      return undefined;
    });

    act(() => {
      useTutorDrawerStore.getState().closeTutor();
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_ann",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("pdf-viewer");
    await screen.findByTestId("pdf-canvas");

    // 1. Toggle page 1 bookmark on and verify badge appears
    fireEvent.click(screen.getByTestId("pdf-bookmark-toggle"));
    await screen.findByTestId("pdf-page-bookmark-badge-1");
    expect(annotationsStore.some((a) => a.kind === "bookmark" && a.page === 1)).toBe(true);

    // 2. Select text in pdf-text-layer -> click sky swatch -> saves persistent highlight
    const textLayer = screen.getByTestId("pdf-text-layer");
    const span = document.createElement("span");
    span.textContent = "Heisenberg uncertainty principle";
    textLayer.appendChild(span);

    const range = document.createRange();
    range.setStart(span.firstChild!, 0);
    range.setEnd(span.firstChild!, span.textContent.length);
    const mockRect = {
      top: 120,
      left: 80,
      bottom: 140,
      right: 280,
      width: 200,
      height: 20,
      x: 80,
      y: 120,
      toJSON: () => ({}),
    } as DOMRect;
    range.getBoundingClientRect = () => mockRect;
    range.getClientRects = () => [mockRect] as unknown as DOMRectList;

    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    fireEvent.mouseUp(screen.getByTestId("pdf-scroll-container"));

    const skySwatch = await screen.findByTestId("pdf-highlight-swatch-sky");
    fireEvent.click(skySwatch);

    const newHighlightOverlay = await screen.findByTestId("pdf-annotation-highlight-ann_new_2");
    expect(newHighlightOverlay).toBeInTheDocument();
    const createdHl = annotationsStore.find((a) => a.id === "ann_new_2")!;
    expect(createdHl.color).toBe("sky");
    expect(createdHl.quoteText).toBe("Heisenberg uncertainty principle");
    expect(createdHl.rectsJson).toBeTruthy();

    // 3. Click persisted highlight overlay -> opens Annotations tab and focuses card
    sel.removeAllRanges();
    fireEvent.click(newHighlightOverlay);
    await screen.findByTestId("annotations-sidebar");
    expect(screen.getByTestId("annotation-card-ann_new_2")).toBeInTheDocument();
    expect(newHighlightOverlay.className).not.toMatch(/\b(?:ring|border-b)-/);

    sel.addRange(range);
    fireEvent.mouseUp(screen.getByTestId("pdf-scroll-container"));
    const picker = await screen.findByTestId("pdf-highlight-swatch-custom");
    fireEvent.change(picker, { target: { value: "#653aaa" } });
    sel.removeAllRanges();
    fireEvent(document, new Event("selectionchange"));
    fireEvent.change(picker, { target: { value: "#6633cc" } });
    expect(annotationsStore.find(a => a.id === "ann_new_3")).toBeUndefined();
    fireEvent.click(screen.getByTestId("pdf-highlight-apply"));
    const custom = await screen.findByTestId("pdf-annotation-highlight-ann_new_3");
    expect(custom).toHaveStyle({ backgroundColor: "#6633cc" });
    expect(annotationsStore.find(a => a.id === "ann_new_3")?.quoteText).toBe(span.textContent);

    // 4. Filter by highlight, edit note + color, verify update persists
    fireEvent.click(screen.getByTestId("annotations-filter-highlight"));
    expect(screen.queryByTestId("annotation-card-ann_new_1")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("annotation-edit-ann_new_2"));
    fireEvent.click(screen.getByTestId("annotation-edit-color-rose"));
    fireEvent.change(screen.getByTestId("annotation-edit-input-ann_new_2"), {
      target: { value: "Delta x * Delta p >= hbar / 2" },
    });
    fireEvent.click(screen.getByTestId("annotation-edit-save-ann_new_2"));
    await waitFor(() =>
      expect(screen.getByTestId("annotation-card-ann_new_2")).toHaveTextContent(
        "Delta x * Delta p >= hbar / 2",
      ),
    );
    expect(annotationsStore.find((a) => a.id === "ann_new_2")?.color).toBe("rose");

    // 5. Jump to page 2 from existing highlight card
    fireEvent.click(screen.getByTestId("annotation-jump-ann_existing"));
    await waitFor(() => expect(mockGetPage).toHaveBeenCalledWith(2));

    // 6. 1-click turn highlight into Flashcard
    fireEvent.click(screen.getByTestId("annotation-flashcard-ann_existing"));
    expect(await screen.findByTestId("flashcard-quick-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("关闭"));

    // 7. 1-click send highlight to Tutor
    fireEvent.click(screen.getByTestId("annotation-tutor-ann_existing"));
    expect(useTutorDrawerStore.getState().isOpen).toBe(true);
    expect(useTutorDrawerStore.getState().context?.page).toBe(2);
    expect(useTutorDrawerStore.getState().context?.selectionText).toContain("Schrodinger equation");

    // 8. Delete annotation
    fireEvent.click(screen.getByTestId("annotation-delete-ann_new_2"));
    await waitFor(() =>
      expect(screen.queryByTestId("annotation-card-ann_new_2")).not.toBeInTheDocument(),
    );
  });
});
