import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import { useErrorText } from "@/lib/errors";
import {
  mockInvoke,
  mockPdfGetPage,
  mockScrollIntoView,
  mockState,
  resetMockState,
} from "./setup";

async function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  await act(async () => {
    await preloadRouteForPathname(initialRoute);
    await router.navigate(initialRoute);
  });
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

function seedSampleMaterial(
  kind: "pdf" | "pptx" | "md" = "pptx",
  overrides?: Partial<(typeof mockState.materials)[0]>,
) {
  const now = Date.now();
  const mat = {
    id: `mat-${kind}`,
    courseId: "c1",
    kind,
    title: `Sample.${kind}`,
    filePath: `C:\\data\\Sample.${kind}`,
    sha256: "b".repeat(64),
    pageCount: 5,
    parseStatus: "ready" as const,
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
    ...overrides,
  };
  resetMockState({
    settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    courses: [
      {
        id: "c1",
        title: "Algorithms",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: now,
        updatedAt: now,
      },
    ],
    materials: [mat],
    details: {
      [mat.id]: {
        material: mat,
        sections: [
          {
            id: "s1",
            materialId: mat.id,
            parentId: null,
            ord: 0,
            level: 1,
            title: "Section 1",
            pageStart: 1,
            pageEnd: 5,
          },
        ],
        slideImages:
          kind === "pptx"
            ? [
                { page: 1, imagePath: "s1.png", notes: "Speaker note 1" },
                { page: 2, imagePath: "s2.png", notes: "Speaker note 2" },
                { page: 3, imagePath: "s3.png", notes: "Speaker note 3" },
              ]
            : [],
        textContent: kind === "md" ? "# Markdown Heading\nSample body" : null,
      },
    },
  });
  return mat;
}

describe("M1 Frontend Views, Reader & Localization E2E", () => {
  it("T1-M1-03-5: useErrorText renders localized legacy_format_needs_libreoffice guidance in zh-CN and en-US", async () => {
    function ErrorProbe({ code, msg }: { code: string; msg: string }) {
      const errorText = useErrorText();
      return <div data-testid="err">{errorText({ code, message: msg })}</div>;
    }
    await initI18n("zh-CN");
    const { rerender } = render(<ErrorProbe code="legacy_format_needs_libreoffice" msg="missing" />);
    expect(screen.getByTestId("err").textContent).not.toContain("未知错误");
    expect(screen.getByTestId("err").textContent).toContain("LibreOffice");

    await act(async () => {
      await initI18n("en-US");
    });
    rerender(<ErrorProbe code="legacy_format_needs_libreoffice" msg="missing" />);
    expect((screen.getByTestId("err").textContent ?? "").toLowerCase()).toMatch(/libreoffice|pptx|docx/);
  });

  it("T2-M1-03-5: legacy_format_needs_libreoffice renders distinctly from generic parse_failed", async () => {
    function ErrorProbe({ code }: { code: string }) {
      const errorText = useErrorText();
      return <div data-testid="err">{errorText({ code, message: "detail" })}</div>;
    }
    await initI18n("en-US");
    const { rerender } = render(<ErrorProbe code="legacy_format_needs_libreoffice" />);
    const legacy = screen.getByTestId("err").textContent;
    rerender(<ErrorProbe code="parse_failed" />);
    expect(legacy).not.toBe(screen.getByTestId("err").textContent);
  });

  it("T1-M1-05-5: Reader displays visionSkippedReason warning banner when vision fallback occurred", async () => {
    seedSampleMaterial("pptx", { visionUsed: false, visionSkippedReason: "no_vision_model" });
    await initI18n("en-US");
    await renderApp("/reader/mat-pptx");

    const banner = await screen.findByTestId("vision-skipped-banner");
    expect(banner).toBeInTheDocument();
    expect(within(banner).getByText("Image content may be incomplete")).toBeInTheDocument();
    expect(
      within(banner).getByText("No vision-capable model is configured for the Main or Vision role."),
    ).toBeInTheDocument();
    const link = within(banner).getByRole("link", { name: "Configure vision model" });
    expect(link).toHaveAttribute("href", "#/settings?tab=models");
  });

  it("T1-M1-11-1: PDF reader loads bytes via material_read_bytes and renders viewer controls", async () => {
    seedSampleMaterial("pdf");
    await initI18n("en-US");
    await renderApp("/reader/mat-pdf");

    const viewer = await screen.findByTestId("pdf-viewer");
    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("material_read_bytes", { id: "mat-pdf" });
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(1));

    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("100%");
    fireEvent.click(within(viewer).getByLabelText("Zoom in"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("125%");
    fireEvent.click(within(viewer).getByLabelText("Reset zoom"));
    expect(screen.getByTestId("pdf-zoom-value")).toHaveTextContent("100%");

    fireEvent.click(within(viewer).getByLabelText("Next page"));
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(2));
    expect((within(viewer).getByLabelText("Jump to page") as HTMLInputElement).value).toBe("2");
  });

  it("T1-M1-11-2: PPTX reader loads slide images via material_read_slide_image and speaker notes", async () => {
    seedSampleMaterial("pptx");
    await initI18n("en-US");
    await renderApp("/reader/mat-pptx");

    await screen.findByTestId("slide-viewer");
    const mainImg = await screen.findByTestId("slide-main-image");
    expect(mainImg).toHaveAttribute("src", expect.stringMatching(/^data:image\/png;base64,/));
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Speaker note 1");
    expect(mockInvoke).toHaveBeenCalledWith("material_read_slide_image", { materialId: "mat-pptx", page: 1 });

    fireEvent.click(screen.getByTestId("slide-thumb-2"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("material_read_slide_image", { materialId: "mat-pptx", page: 2 }),
    );
    expect(await screen.findByText("Page 2 / 3")).toBeInTheDocument();
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Speaker note 2");
  });

  it("T1-M1-11-3: Structured MD/DOCX/EPUB/TXT reader renders section outline and content", async () => {
    seedSampleMaterial("md");
    mockState.details["mat-md"].sections = [
      { id: "s1", materialId: "mat-md", parentId: null, ord: 0, level: 1, title: "Intro", pageStart: 1, pageEnd: 1 },
      { id: "s2", materialId: "mat-md", parentId: null, ord: 1, level: 1, title: "Details", pageStart: 2, pageEnd: 2 },
    ];
    mockState.details["mat-md"].textContent = "# Intro\n\nAlpha\n\n# Details\n\nKS_MD_BODY";
    await initI18n("en-US");
    await renderApp("/reader/mat-md");

    const outline = await screen.findByTestId("outline-sidebar");
    expect(within(outline).getByText("Intro")).toBeInTheDocument();
    expect(within(outline).getByText("Details")).toBeInTheDocument();

    const textReader = screen.getByTestId("text-reader");
    expect(within(textReader).getByRole("heading", { level: 1, name: "Intro" })).toBeInTheDocument();
    expect(textReader).toHaveTextContent("KS_MD_BODY");

    mockScrollIntoView.mockClear();
    fireEvent.click(within(outline).getByText("Details"));
    await waitFor(() => expect(mockScrollIntoView).toHaveBeenCalled());
  });

  it("T1-M1-11-4: Citation jump-to-page query parameter activates target page in reader", async () => {
    seedSampleMaterial("pptx");
    await initI18n("en-US");
    await renderApp("/reader/mat-pptx?page=3");

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("material_read_slide_image", { materialId: "mat-pptx", page: 3 }),
    );
    expect(await screen.findByText("Page 3 / 3")).toBeInTheDocument();
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Speaker note 3");
  });

  it("T1-M1-11-5: Reader surfaces material warnings cleanly", async () => {
    seedSampleMaterial("pdf", { warnings: ["Low text density detected on page 2"] });
    await initI18n("en-US");
    await renderApp("/reader/mat-pdf");

    const warnBanner = await screen.findByTestId("extra-warnings-banner");
    expect(warnBanner).toHaveTextContent("Parse warnings");
    expect(warnBanner).toHaveTextContent("Low text density detected on page 2");
  });

  it("T2-M1-11-1: Missing material ID in reader renders localized material_not_found state", async () => {
    resetMockState({ settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} } });
    await initI18n("en-US");
    const { unmount } = await renderApp("/reader/nonexistent-id");

    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("material_get", { id: "nonexistent-id" }));
    expect(await screen.findByText(/Material not found.*nonexistent-id/)).toBeInTheDocument();
    unmount();

    resetMockState({ settings: { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} } });
    await initI18n("zh-CN");
    await renderApp("/reader/missing-zh");
    expect(await screen.findByText(/找不到该资料.*missing-zh/)).toBeInTheDocument();
  });

  it("T2-M1-11-2: Failed material status in reader renders failure state without crashing", async () => {
    seedSampleMaterial("pdf", { parseStatus: "failed", warnings: ["Corrupt PDF header"] });
    await initI18n("en-US");
    await renderApp("/reader/mat-pdf");

    const failedBanner = await screen.findByTestId("material-failed-banner");
    expect(failedBanner).toHaveAttribute("role", "alert");
    expect(failedBanner).toHaveTextContent("This material failed to parse");
    expect(screen.getByTestId("extra-warnings-banner")).toHaveTextContent("Corrupt PDF header");
  });

  it("T2-M1-11-3: Out-of-bounds citation page clamps safely to [1, pageCount]", async () => {
    seedSampleMaterial("pdf", { pageCount: 5 });
    await initI18n("en-US");
    const { unmount } = await renderApp("/reader/mat-pdf?page=999");

    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(5));
    await waitFor(() =>
      expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("5"),
    );
    unmount();

    seedSampleMaterial("pptx", { pageCount: 5 });
    const { unmount: unmount2 } = await renderApp("/reader/mat-pptx?page=999");
    expect(await screen.findByText("Page 3 / 3")).toBeInTheDocument();
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("Speaker note 3");
    unmount2();

    seedSampleMaterial("pdf", { pageCount: 5 });
    await renderApp("/reader/mat-pdf?page=-5");
    await waitFor(() =>
      expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("1"),
    );
  });

  it("T2-M1-11-4: PPTX with empty slideImages shows fallback without broken img crash", async () => {
    seedSampleMaterial("pptx");
    mockState.details["mat-pptx"].slideImages = [];
    await initI18n("en-US");
    await renderApp("/reader/mat-pptx");

    expect(await screen.findByText("No rendered slide images available.")).toBeInTheDocument();
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
  });

  it("T2-M1-11-5: Document with empty sections renders content without outline crash", async () => {
    seedSampleMaterial("md");
    mockState.details["mat-md"].sections = [];
    await initI18n("en-US");
    await renderApp("/reader/mat-md");

    const outline = await screen.findByTestId("outline-sidebar");
    expect(within(outline).getByText("No section outline available.")).toBeInTheDocument();
    const reader = screen.getByTestId("text-reader");
    expect(reader).toHaveTextContent("Markdown Heading");
    expect(reader).toHaveTextContent("Sample body");
  });

  it("T1-M1-12-1: Courses view lists explicit courses via course_list and excludes implicit courses", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [
        { id: "c1", title: "Algorithms", description: null, isImplicit: false, materialCount: 0, createdAt: now, updatedAt: now },
        { id: "imp-1", title: "HiddenImplicit", description: null, isImplicit: true, materialCount: 1, createdAt: now, updatedAt: now },
      ],
    });
    await initI18n("en-US");
    await renderApp("/courses");

    expect(await screen.findByText("Algorithms")).toBeInTheDocument();
    expect(screen.queryByText("HiddenImplicit")).not.toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("course_list", { includeImplicit: false });
  });

  it("T1-M1-12-2: Single-File mode displays implicit materials and Promote action", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [
        { id: "imp-1", title: "Quick.pdf", description: null, isImplicit: true, materialCount: 1, createdAt: now, updatedAt: now },
      ],
      materials: [
        {
          id: "m-imp", courseId: "imp-1", kind: "pdf", title: "Quick.pdf", filePath: "C:\\Quick.pdf",
          sha256: "c".repeat(64), pageCount: 2, parseStatus: "ready", lang: "en",
          visionUsed: false, visionSkippedReason: null, warnings: [], createdAt: now, updatedAt: now,
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/files");

    expect(await screen.findByTestId("standalone-file-m-imp")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("standalone-manage-m-imp"));
    fireEvent.click(screen.getByRole("button", { name: "Promote to course" }));

    const form = await screen.findByTestId("promote-course-form");
    const titleInput = within(form).getByLabelText("Course title");
    fireEvent.change(titleInput, { target: { value: "Promoted Quick" } });
    fireEvent.click(within(form).getByRole("button", { name: "Promote" }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("course_promote", {
        courseId: "imp-1",
        title: "Promoted Quick",
        description: null,
      }),
    );
    expect(await screen.findByRole("heading", { name: "Promoted Quick" })).toBeInTheDocument();
  });

  it("T1-M1-12-3: Move to Course flow invokes material_move_to_course", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [
        { id: "imp-1", title: "Quick.pdf", description: null, isImplicit: true, materialCount: 1, createdAt: now, updatedAt: now },
        { id: "c-exp-1", title: "Course One", description: null, isImplicit: false, materialCount: 0, createdAt: now, updatedAt: now },
        { id: "c-exp-2", title: "Target Course", description: null, isImplicit: false, materialCount: 0, createdAt: now, updatedAt: now },
      ],
      materials: [
        {
          id: "m-imp", courseId: "imp-1", kind: "pdf", title: "Quick.pdf", filePath: "C:\\Quick.pdf",
          sha256: "c".repeat(64), pageCount: 2, parseStatus: "ready", lang: "en",
          visionUsed: false, visionSkippedReason: null, warnings: [], createdAt: now, updatedAt: now,
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/files");

    expect(await screen.findByTestId("standalone-file-m-imp")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("standalone-manage-m-imp"));
    const select = screen.getByLabelText("Move to course");
    fireEvent.change(select, { target: { value: "c-exp-2" } });
    fireEvent.click(screen.getByRole("button", { name: "Move" }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("material_move_to_course", {
        materialId: "m-imp",
        targetCourseId: "c-exp-2",
      }),
    );
    expect(await screen.findByText("No standalone files yet")).toBeInTheDocument();
    expect(screen.queryByTestId("standalone-file-m-imp")).not.toBeInTheDocument();
  });

  it("T1-M1-12-4: Study Plans view loads plans and renders goal/deadline and detail view", async () => {
    seedSampleMaterial("pdf");
    mockState.plans = [
      {
        id: "p1",
        title: "期末冲刺：高数 + 操作系统",
        goal: "Review all chapters",
        deadline: Date.UTC(2027, 0, 15),
        courseId: null,
        materialIds: ["mat-pdf"],
        createdAt: Date.now(),
        updatedAt: Date.now(),
      },
    ];
    await initI18n("en-US");
    await renderApp("/plans");

    const card = await screen.findByTestId("plan-card-p1");
    expect(within(card).getByText("期末冲刺：高数 + 操作系统")).toBeInTheDocument();
    expect(within(card).getByText("Review all chapters")).toBeInTheDocument();
    expect(within(card).getByText(/Deadline:/)).toBeInTheDocument();
    expect(within(card).getByText("1 materials")).toBeInTheDocument();

    fireEvent.click(within(card).getByRole("link", { name: "Open" }));
    expect(await screen.findByText("Materials in this plan")).toBeInTheDocument();
    expect(screen.getByText("Sample.pdf")).toBeInTheDocument();
  });

  it("T1-M1-12-5: Course detail view renders in-view hybrid search bar and navigates to citation page", async () => {
    seedSampleMaterial("pdf");
    mockState.searchHits = [
      {
        chunkId: "ck-dijkstra",
        materialId: "mat-pdf",
        materialTitle: "Sample.pdf",
        courseId: "c1",
        sectionId: "s1",
        sectionTitle: "Graph Traversal",
        pageStart: 4,
        pageEnd: 4,
        bboxJson: null,
        snippet: "Dijkstra shortest path algorithm",
        score: 0.91,
      },
    ];
    await initI18n("en-US");
    await renderApp("/courses/c1");

    const searchPanel = await screen.findByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "Dijkstra" } });
    fireEvent.submit(input.closest("form")!);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "rag_search",
        expect.objectContaining({ query: "Dijkstra", courseId: "c1" }),
      ),
    );
    const hitBtn = await within(searchPanel).findByText(/Dijkstra shortest path algorithm/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("material-reader-page")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(4));
  });

  it("T2-M1-12-1: Empty states on /courses, /files, and /plans render cleanly", async () => {
    resetMockState({ settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} } });
    await initI18n("en-US");

    const u1 = await renderApp("/courses");
    expect(await screen.findByText("No courses yet")).toBeInTheDocument();
    u1.unmount();

    const u2 = await renderApp("/files");
    expect(await screen.findByText("No standalone files yet")).toBeInTheDocument();
    u2.unmount();

    await renderApp("/plans");
    expect(await screen.findByText("No study plans yet")).toBeInTheDocument();
  });

  it("T2-M1-12-2: Course deletion updates course list cleanly", async () => {
    seedSampleMaterial("pdf");
    await initI18n("en-US");
    await renderApp("/courses");

    const card = await screen.findByTestId("course-card-c1");
    expect(within(card).getByText("Algorithms")).toBeInTheDocument();
    expect(within(card).queryByRole("button", { name: "Delete" })).not.toBeInTheDocument();
    fireEvent.click(within(card).getByRole("button", { name: /More actions/ }));
    fireEvent.click(within(card).getByRole("button", { name: "Delete" }));

    expect(window.confirm).not.toHaveBeenCalled();
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("course_delete", { id: "c1" }));
    expect(await screen.findByText("No courses yet")).toBeInTheDocument();
    expect(screen.queryByTestId("course-card-c1")).not.toBeInTheDocument();
  });

  it("T2-M1-12-3: Single-file view handles zero explicit courses gracefully", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [
        { id: "imp-1", title: "Quick.pdf", description: null, isImplicit: true, materialCount: 1, createdAt: now, updatedAt: now },
      ],
      materials: [
        {
          id: "m-imp", courseId: "imp-1", kind: "pdf", title: "Quick.pdf", filePath: "C:\\Quick.pdf",
          sha256: "c".repeat(64), pageCount: 2, parseStatus: "ready", lang: "en",
          visionUsed: false, visionSkippedReason: null, warnings: [], createdAt: now, updatedAt: now,
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/files");

    expect(await screen.findByText("Quick.pdf")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("standalone-manage-m-imp"));
    expect(screen.getByRole("button", { name: "Promote to course" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Move" })).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Move to course")).not.toBeInTheDocument();
  });

  it("T2-M1-12-4: Study plan with past deadline and null goal renders without error", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      plans: [
        {
          id: "p-past",
          title: "Past Plan",
          goal: null,
          deadline: Date.UTC(2020, 0, 1),
          courseId: null,
          materialIds: [],
          createdAt: Date.now(),
          updatedAt: Date.now(),
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/plans");

    const card = await screen.findByTestId("plan-card-p-past");
    expect(within(card).getByText("Past Plan")).toBeInTheDocument();
    expect(within(card).getByText(/Deadline:/)).toBeInTheDocument();
    expect(within(card).getByText("0 materials")).toBeInTheDocument();
  });

  it("T2-M1-12-5: Rapid language toggle re-renders M1 views cleanly between zh-CN and en-US", async () => {
    resetMockState({ settings: { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} } });
    await initI18n("zh-CN");
    await renderApp("/courses");

    const sidebar = await screen.findByTestId("app-sidebar");
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    await screen.findByTestId("nav-learning-sublinks");
    expect(await screen.findByRole("link", { name: "课程" })).toBeInTheDocument();
    const langBtn = screen.getByTitle("切换语言");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);

    expect(await screen.findByRole("link", { name: "Courses" })).toBeInTheDocument();
    expect(mockState.settings.uiLang).toBe("en-US");

    fireEvent.click(screen.getByRole("link", { name: "Study plans" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Study plans" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "Standalone files" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Standalone files" })).toBeInTheDocument();

    fireEvent.click(screen.getByTitle("Switch language"));
    expect(await screen.findByRole("heading", { level: 1, name: "单文件资料" })).toBeInTheDocument();
    expect(mockState.settings.uiLang).toBe("zh-CN");
  });

  it("T3-11: Bilingual zh-CN <-> en-US and dark theme persist across M1 routes", async () => {
    seedSampleMaterial("md");
    mockState.settings = { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} };
    mockState.plans = [
      {
        id: "p-t311",
        title: "Persistence Plan",
        goal: "Verify persistence",
        deadline: null,
        courseId: "c1",
        materialIds: ["mat-md"],
        createdAt: Date.now(),
        updatedAt: Date.now(),
      },
    ];
    await initI18n("zh-CN");
    await renderApp("/courses");

    expect(await screen.findByText("Algorithms")).toBeInTheDocument();
    const sidebar = await screen.findByTestId("app-sidebar");
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    await screen.findByTestId("nav-learning-sublinks");
    const langBtn = screen.getByTitle("切换语言");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);
    expect(await screen.findByRole("link", { name: "Courses" })).toBeInTheDocument();

    const themeBtn = screen.getByTitle("Toggle theme");
    fireEvent.click(themeBtn);
    await waitFor(() => expect(document.documentElement.classList.contains("dark")).toBe(true));
    expect(document.documentElement.lang).toBe("en-US");
    expect(mockState.settings.theme).toBe("dark");
    expect(mockState.settings.uiLang).toBe("en-US");
    expect(mockInvoke).toHaveBeenCalledWith(
      "settings_set",
      expect.objectContaining({
        settings: expect.objectContaining({ uiLang: "en-US", theme: "dark" }),
      }),
    );

    // Navigate across /plans, /files, and /reader/mat-md preserving dark theme & en-US
    fireEvent.click(screen.getByRole("link", { name: "Study plans" }));
    expect(await screen.findByText("Persistence Plan")).toBeInTheDocument();
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.lang).toBe("en-US");

    fireEvent.click(screen.getByRole("link", { name: "Standalone files" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Standalone files" })).toBeInTheDocument();
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    await act(async () => {
      await router.navigate("/reader/mat-md");
    });
    expect(await screen.findByTestId("text-reader")).toBeInTheDocument();
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.lang).toBe("en-US");
  });
});
