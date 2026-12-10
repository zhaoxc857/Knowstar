import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  mockInvoke,
  mockPdfGetPage,
  mockState,
  resetMockState,
  type MockCourse,
  type MockMaterial,
  type MockMaterialDetail,
  type MockSearchHit,
  type MockStudyPlan,
} from "./setup";

interface BridgePayload {
  scenario: string;
  courses: MockCourse[];
  materials: MockMaterial[];
  details: Record<string, MockMaterialDetail>;
  plans: MockStudyPlan[];
  searchHits: MockSearchHit[];
  materialBytes: Record<string, number[]>;
  slideImages: Record<string, Record<number, string>>;
  importError: { code: string; message: string } | null;
  extra: Record<string, unknown>;
}

function loadBridge(): BridgePayload {
  const bridgePath = process.env.KS_E2E_BRIDGE_JSON;
  if (!bridgePath || !fs.existsSync(bridgePath)) {
    throw new Error(`KS_E2E_BRIDGE_JSON not set or missing: ${bridgePath ?? "<unset>"}`);
  }
  const raw = fs.readFileSync(bridgePath, "utf-8");
  return JSON.parse(raw) as BridgePayload;
}

async function hydrateFromBridge(): Promise<BridgePayload> {
  const bridge = loadBridge();
  resetMockState({
    settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    courses: bridge.courses,
    materials: bridge.materials,
    details: bridge.details,
    plans: bridge.plans,
    searchHits: bridge.searchHits,
    materialBytes: bridge.materialBytes ?? {},
    slideImages: bridge.slideImages ?? {},
    importErrorCode: bridge.importError?.code ?? null,
  });
  await initI18n("en-US");
  return bridge;
}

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

describe("Cross-Layer Rust -> Sidecar -> Frontend E2E", () => {
  it("T3-01: Full import -> embed -> rag_search -> reader citation page jump", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const mat = bridge.materials[0];
    await renderApp(`/courses/${course.id}`);

    const searchPanel = await screen.findByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "KS_PDF_PAGE3_DIJKSTRA" } });
    fireEvent.submit(input.closest("form")!);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "rag_search",
        expect.objectContaining({ query: "KS_PDF_PAGE3_DIJKSTRA", courseId: course.id }),
      ),
    );
    const hitBtn = await within(searchPanel).findByText(/KS_PDF_PAGE3_DIJKSTRA/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("material_read_bytes", { id: mat.id });
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(3));
    expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("3");
  });

  it("T3-06: No vision model -> RapidOCR fallback + localized visionSkippedReason banner", async () => {
    const bridge = await hydrateFromBridge();
    const mat = bridge.materials[0];
    await renderApp(`/reader/${mat.id}`);

    const banner = await screen.findByTestId("vision-skipped-banner");
    expect(within(banner).getByText("Image content may be incomplete")).toBeInTheDocument();
    expect(
      within(banner).getByText("No vision-capable model is configured for the Main or Vision role."),
    ).toBeInTheDocument();
    expect(within(banner).getByRole("link", { name: "Configure vision model" })).toHaveAttribute(
      "href",
      "#/settings?tab=models",
    );

    const langBtn = screen.getByTitle("Switch language");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);

    expect(await screen.findByText("图像内容可能缺失")).toBeInTheDocument();
    expect(
      screen.getByText("主模型与识图模型均未配置支持识图的模型。"),
    ).toBeInTheDocument();
  });

  it("T3-09: Legacy .doc error propagation -> MaterialImportPanel localized LibreOffice guidance", async () => {
    await hydrateFromBridge();
    await renderApp("/files");

    const panel = await screen.findByTestId("material-import-panel");
    const input = within(panel).getByLabelText("File path");
    fireEvent.change(input, { target: { value: "C:\\fixtures\\legacy_doc.doc" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Import" }));

    const guidance = await screen.findByTestId("legacy-format-guidance");
    expect(guidance).toHaveTextContent("Legacy .ppt / .doc format requires conversion");
    expect(guidance).toHaveTextContent("LibreOffice");

    const langBtn = screen.getByTitle("Switch language");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);

    expect(await screen.findByText("旧版 .ppt / .doc 格式需要转换")).toBeInTheDocument();
  });

  it("T4-01: CS/Algorithms course (PDF + PPTX + MD) search -> PPTX slide 3 & speaker notes", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const pptxMat = bridge.materials.find((m) => m.kind === "pptx")!;
    await renderApp(`/courses/${course.id}`);

    for (const m of bridge.materials) {
      expect(await screen.findByTestId(`material-card-${m.id}`)).toBeInTheDocument();
    }

    const searchPanel = screen.getByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "KS_PPTX_NOTE_SLIDE3" } });
    fireEvent.submit(input.closest("form")!);

    const hitBtn = await within(searchPanel).findByText(/KS_PPTX_NOTE_SLIDE3/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("slide-viewer")).toBeInTheDocument();
    expect(await screen.findByText("Page 3 / 3")).toBeInTheDocument();
    expect(screen.getByTestId("slide-speaker-notes")).toHaveTextContent("KS_PPTX_NOTE_SLIDE3");
    expect(mockInvoke).toHaveBeenCalledWith("material_read_slide_image", {
      materialId: pptxMat.id,
      page: 3,
    });
    expect(await screen.findByTestId("slide-main-image")).toHaveAttribute(
      "src",
      expect.stringMatching(/^data:image\/png;base64,/),
    );
  });

  it("T4-02: STEM scanned handout (Vision Bridge) + calculus textbook -> page 5 Taylor citation", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const scanMat = bridge.materials.find((m) => m.pageCount === 1)!;
    expect(scanMat).toBeDefined();
    expect(scanMat.visionUsed).toBe(true);

    await renderApp(`/courses/${course.id}`);
    const searchPanel = await screen.findByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "KS_CALC_PAGE5_TAYLOR" } });
    fireEvent.submit(input.closest("form")!);

    const hitBtn = await within(searchPanel).findByText(/KS_CALC_PAGE5_TAYLOR/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(5));
    expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("5");
  });

  it("T4-03: Humanities seminar EPUB + DOCX + moved TXT -> TextReader outline & content", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp(`/courses/${course.id}`);

    for (const m of bridge.materials) {
      expect(await screen.findByTestId(`material-card-${m.id}`)).toBeInTheDocument();
    }

    const searchPanel = screen.getByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "KS_EPUB_CH1" } });
    fireEvent.submit(input.closest("form")!);

    const hitBtn = await within(searchPanel).findByText(/KS_EPUB_CH1/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("outline-sidebar")).toBeInTheDocument();
    expect(await screen.findByTestId("text-reader")).toHaveTextContent("KS_EPUB_CH1");
  });

  it("T4-04: Final exam cross-course study plan -> PlanDetailPage search & reader jump", async () => {
    const bridge = await hydrateFromBridge();
    const plan = bridge.plans[0];
    await renderApp(`/plans/${plan.id}`);

    expect(await screen.findByRole("heading", { name: plan.title })).toBeInTheDocument();
    expect(screen.getByText("Materials in this plan")).toBeInTheDocument();

    const searchPanel = screen.getByTestId("search-panel");
    const input = within(searchPanel).getByPlaceholderText(/Search keywords/);
    fireEvent.change(input, { target: { value: "KS_CALC_PAGE5_TAYLOR" } });
    fireEvent.submit(input.closest("form")!);

    const hitBtn = await within(searchPanel).findByText(/KS_CALC_PAGE5_TAYLOR/);
    fireEvent.click(hitBtn);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(5));
  });

  it("T4-05: Offline zero-key single-file -> promote -> vision-skipped banner & PDF reader", async () => {
    const bridge = await hydrateFromBridge();
    const promoted = bridge.courses.find((c) => !c.isImplicit)!;
    const mat = bridge.materials[0];
    await renderApp(`/courses/${promoted.id}`);

    expect(await screen.findByRole("heading", { name: promoted.title })).toBeInTheDocument();
    const card = await screen.findByTestId(`material-card-${mat.id}`);
    expect(within(card).getByText("Vision skipped")).toBeInTheDocument();

    fireEvent.click(within(card).getByRole("link", { name: "Open in reader" }));
    expect(await screen.findByTestId("vision-skipped-banner")).toBeInTheDocument();
    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
  });

  it("T4-06: Bilingual switch, legacy .doc guidance & shimmed conversion reader", async () => {
    const bridge = await hydrateFromBridge();
    const courseA = bridge.courses.find((c) => c.title === "Legacy Course A")!;
    const matA = bridge.materials.find((m) => m.courseId === courseA.id)!;

    await renderApp("/files");
    const panel = await screen.findByTestId("material-import-panel");
    const input = within(panel).getByLabelText("File path");
    fireEvent.change(input, { target: { value: "C:\\fixtures\\legacy_doc.doc" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Import" }));

    expect(await screen.findByTestId("legacy-format-guidance")).toHaveTextContent(
      "Legacy .ppt / .doc format requires conversion",
    );

    const langBtn = screen.getByTitle("Switch language");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);
    expect(await screen.findByText("旧版 .ppt / .doc 格式需要转换")).toBeInTheDocument();

    mockState.importErrorCode = null;
    await renderApp(`/reader/${matA.id}`);
    expect(await screen.findByTestId("text-reader")).toHaveTextContent("KS_DOCX_TOKEN");
  });
});
