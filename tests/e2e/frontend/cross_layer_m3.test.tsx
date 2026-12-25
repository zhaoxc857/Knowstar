import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  mockDialogSave,
  mockInvoke,
  mockState,
  resetMockState,
  type MockArtifactDetail,
  type MockArtifactSummary,
  type MockAttempt,
  type MockCourse,
  type MockDailyTask,
  type MockKnowledgeGraphEdge,
  type MockKnowledgeGraphNode,
  type MockKnowledgePointView,
  type MockMaterial,
  type MockMaterialDetail,
  type MockMistake,
  type MockQuestion,
  type MockResolvedChunk,
  type MockReviewCard,
  type MockSearchHit,
  type MockSkill,
  type MockStudyPlan,
  type MockTaskDetailView,
} from "./setup";

interface BridgePayloadM3 {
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
  skills?: MockSkill[];
  tasks?: MockTaskDetailView[];
  knowledgePoints?: MockKnowledgePointView[];
  artifacts?: Array<MockArtifactSummary | MockArtifactDetail>;
  resolvedChunks?: Record<string, MockResolvedChunk>;
  exportPaths?: Record<string, string>;
  questions?: MockQuestion[];
  attempts?: MockAttempt[];
  mistakes?: MockMistake[];
  reviewCards?: MockReviewCard[];
  knowledgeGraph?: { nodes: MockKnowledgeGraphNode[]; edges: MockKnowledgeGraphEdge[] };
  todayTasks?: MockDailyTask[];
}

function loadBridge(): BridgePayloadM3 {
  const bridgePath = process.env.KS_E2E_BRIDGE_JSON;
  if (!bridgePath || !fs.existsSync(bridgePath)) {
    throw new Error(`KS_E2E_BRIDGE_JSON not set or missing: ${bridgePath ?? "<unset>"}`);
  }
  return JSON.parse(fs.readFileSync(bridgePath, "utf-8")) as BridgePayloadM3;
}

async function hydrateFromBridge(): Promise<BridgePayloadM3> {
  const bridge = loadBridge();
  const primaryCourseId = bridge.courses.find((c) => !c.isImplicit)?.id ?? bridge.courses[0]?.id;
  const graphMap =
    bridge.knowledgeGraph && primaryCourseId
      ? { [primaryCourseId]: bridge.knowledgeGraph }
      : {};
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
    skills: bridge.skills ?? [],
    tasks: bridge.tasks ?? [],
    knowledgePoints: bridge.knowledgePoints ?? [],
    artifacts: (bridge.artifacts ?? []).map((a) =>
      "summary" in a
        ? a
        : { summary: a, contentMd: "", sectionIds: [], citations: {}, metadataJson: "{}" },
    ),
    resolvedChunks: bridge.resolvedChunks ?? {},
    questions: bridge.questions ?? [],
    attempts: bridge.attempts ?? [],
    mistakes: bridge.mistakes ?? [],
    reviewCards: bridge.reviewCards ?? [],
    knowledgeGraph: graphMap,
    todayTasks: bridge.todayTasks ?? [],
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

describe("Cross-Layer M3 Rust -> Sidecar -> Frontend E2E", () => {
  it("T3-M3-01: M2 KP extraction -> Stage 1 preview guide + diagnostic quiz -> Preview UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp(`/courses/${course.id}?tab=preview`);

    const previewArt = (bridge.artifacts ?? [])
      .map((a) => ("summary" in a ? a.summary : a))
      .find((a) => a.stage === "preview")!;
    const escapedTitle = previewArt.title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    expect(await screen.findByText(new RegExp(escapedTitle, "i"))).toBeInTheDocument();
    const previewDetail = (bridge.artifacts ?? []).find(
      (a): a is MockArtifactDetail => "summary" in a && a.summary.stage === "preview",
    );
    expect(previewDetail?.contentMd).toBeTruthy();
    expect(await screen.findByText(/Focus on polynomial approximations/i)).toBeInTheDocument();
    fireEvent.click(await screen.findByTestId("preview-start-diagnostic-btn"));
    const firstQ = (bridge.questions ?? [])[0]!;
    expect(await screen.findByText(firstQ.stem)).toBeInTheDocument();
  });

  it("T3-M3-03: Wrong practice attempt -> auto-captured mistake -> ks.mistakes.classify -> Mistakes UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    const reviewedMistake = (bridge.mistakes ?? []).find(
      (m) => (m.status === "open" || m.status === "reviewed") && Boolean(m.errorReason),
    )!;
    expect(await screen.findByText(reviewedMistake.stem)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "mistakes_list",
      expect.objectContaining({ courseId: course.id }),
    );
  });

  it("T3-M3-05: mistake_photo.png OCR -> mistake -> variant question -> Knowledge Graph mastery UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    const ocrMistake = (bridge.mistakes ?? []).find((m) => Boolean(m.sourceImagePath))!;
    const normalizedStem = ocrMistake.stem.replace(/\s+/g, " ").trim();
    const card = await screen.findByTestId(`mistake-card-${ocrMistake.id}`);
    expect(card).toBeInTheDocument();
    expect(await within(card).findByText(normalizedStem)).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=review`);
    fireEvent.click(await screen.findByTestId("review-subtab-graph"));
    expect(mockInvoke).toHaveBeenCalledWith("knowledge_graph_get", { courseId: course.id });
    const firstNode = (bridge.knowledgeGraph?.nodes ?? [])[0]!;
    expect(await screen.findByTestId(`kg-node-${firstNode.id}`)).toBeInTheDocument();
  });

  it("T3-M3-08: plan_generate_schedule + FSRS due cards -> HomePage Today's Tasks & Review UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp("/");

    const task = (bridge.todayTasks ?? [])[0]!;
    expect(await screen.findByText(task.title)).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=review`);
    const card = (bridge.reviewCards ?? [])[0]!;
    expect(await screen.findByText(card.front)).toBeInTheDocument();
  });

  it("T4-M3-05: Complete 5-stage exam prep flow (200p textbook + deadline) across Preview/Learn/Practice/Mistakes/Review/Home", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;

    await renderApp("/");
    expect(await screen.findByText((bridge.todayTasks ?? [])[0]!.title)).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=preview`);
    expect(await screen.findByTestId("preview-start-diagnostic-btn")).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=practice`);
    const practiceQuestion = (bridge.questions ?? [])[0]!;
    expect(await screen.findByText(practiceQuestion.stem)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "questions_list",
      expect.objectContaining({ courseId: course.id }),
    );
    const appealed = (bridge.attempts ?? []).find((a) => a.appealed);
    expect(appealed).toBeDefined();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=mistakes`);
    expect(await screen.findByText((bridge.mistakes ?? [])[0]!.stem)).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=review`);
    expect(await screen.findByText((bridge.reviewCards ?? [])[0]!.front)).toBeInTheDocument();
  });

  it("T4-M3-06: Exam paper import -> objective/rubric grading -> appeal -> auto-mistake & variant UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    await renderApp(`/courses/${course.id}?tab=practice`);

    for (const q of (bridge.questions ?? []).slice(0, 2)) {
      expect(await screen.findByText(q.stem)).toBeInTheDocument();
    }

    cleanup();
    await renderApp(`/courses/${course.id}?tab=mistakes`);
    const m = (bridge.mistakes ?? [])[0]!;
    expect(await screen.findByText(m.stem)).toBeInTheDocument();
  });

  it("T4-M3-07: Photo OCR mistake -> Knowledge Graph mastery -> Cram & Flashcards -> FSRS review -> Anki export UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\scenario7.apkg");

    await renderApp(`/courses/${course.id}?tab=review`);
    expect(await screen.findByText((bridge.reviewCards ?? [])[0]!.front)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    fireEvent.click(screen.getByTestId("review-rate-3"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "review_submit_rating",
        expect.objectContaining({ rating: 3 }),
      ),
    );
    expect(mockState.reviewCards[0]!.reps).toBeGreaterThanOrEqual(1);

    fireEvent.click(await screen.findByTestId("review-card-tools-toggle"));
    const ankiBtn = screen.getByTestId("review-export-anki-btn");
    expect(ankiBtn).toBeVisible();
    await waitFor(() => expect(ankiBtn).toBeEnabled());
    fireEvent.click(ankiBtn);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_anki",
        expect.objectContaining({
          req: expect.objectContaining({ outputPath: "C:\\exports\\scenario7.apkg" }),
        }),
      ),
    );
  });

  it("T4-M3-08: Cross-course study plan schedule -> HomePage Today's Tasks -> Mindmap export UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\plan_mindmap.html");
    await renderApp("/");

    for (const dt of bridge.todayTasks ?? []) {
      expect(await screen.findByText(dt.title)).toBeInTheDocument();
    }

    cleanup();
    await renderApp(`/courses/${course.id}?tab=review`);
    fireEvent.click(await screen.findByTestId("review-subtab-graph"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("knowledge_graph_get", { courseId: course.id }),
    );
    const mindmapBtn = await screen.findByTestId("kg-mindmap-export-btn");
    await waitFor(() => expect(mindmapBtn).toBeEnabled());
    fireEvent.click(mindmapBtn);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_mindmap",
        expect.objectContaining({
          req: expect.objectContaining({
            courseId: course.id,
            format: "markmap_html",
            outputPath: "C:\\exports\\plan_mindmap.html",
          }),
        }),
      ),
    );
    expect(await screen.findByTestId("kg-mindmap-export-success")).toBeInTheDocument();
  });

  it("T4-M3-11: Multi-day FSRS progression -> Anki .apkg & Mindmap OPML/XMind export UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    mockDialogSave
      .mockResolvedValueOnce("C:\\exports\\roundtrip.apkg")
      .mockResolvedValueOnce("C:\\exports\\roundtrip.opml");

    await renderApp(`/courses/${course.id}?tab=review`);
    expect(await screen.findByText((bridge.reviewCards ?? [])[0]!.front)).toBeInTheDocument();
    fireEvent.click(await screen.findByTestId("review-card-tools-toggle"));
    const ankiBtn = screen.getByTestId("review-export-anki-btn");
    expect(ankiBtn).toBeVisible();
    await waitFor(() => expect(ankiBtn).toBeEnabled());
    fireEvent.click(ankiBtn);

    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("export_anki", expect.anything()));

    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("knowledge_graph_get", { courseId: course.id }),
    );
    const mindmapWrap = await screen.findByTestId("kg-mindmap-export");
    const formatSelect = mindmapWrap.querySelector("select");
    expect(formatSelect).not.toBeNull();
    fireEvent.change(formatSelect!, { target: { value: "opml" } });
    const mindmapBtn = screen.getByTestId("kg-mindmap-export-btn");
    await waitFor(() => expect(mindmapBtn).toBeEnabled());
    fireEvent.click(mindmapBtn);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_mindmap",
        expect.objectContaining({
          req: expect.objectContaining({
            courseId: course.id,
            format: "opml",
            outputPath: "C:\\exports\\roundtrip.opml",
          }),
        }),
      ),
    );
    expect(await screen.findByTestId("kg-mindmap-export-success")).toBeInTheDocument();
  });
});
