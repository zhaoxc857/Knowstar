import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  mockInvoke,
  resetMockState,
  type MockArtifactDetail,
  type MockArtifactSummary,
  type MockCourse,
  type MockKnowledgePointView,
  type MockMaterial,
  type MockMaterialDetail,
  type MockMistake,
  type MockResolvedChunk,
  type MockStudyPlan,
  type MockTutorMessage,
  type MockTutorSession,
} from "./setup";

interface BridgeTutorDetail {
  session?: MockTutorSession;
  messages?: MockTutorMessage[];
}

interface BridgePayloadM4 {
  scenario: string;
  courses: MockCourse[];
  materials: MockMaterial[];
  details: Record<string, MockMaterialDetail>;
  plans: MockStudyPlan[];
  resolvedChunks?: Record<string, MockResolvedChunk>;
  artifacts?: Array<MockArtifactSummary | MockArtifactDetail>;
  knowledgePoints?: MockKnowledgePointView[];
  mistakes?: MockMistake[];
  tutorSessions?: MockTutorSession[];
  tutorDetails?: Record<string, BridgeTutorDetail>;
  extra?: Record<string, unknown>;
}

function loadBridge(): BridgePayloadM4 {
  const bridgePath = process.env.KS_E2E_BRIDGE_JSON;
  if (!bridgePath || !fs.existsSync(bridgePath)) {
    throw new Error(`KS_E2E_BRIDGE_JSON not set or missing: ${bridgePath ?? "<unset>"}`);
  }
  return JSON.parse(fs.readFileSync(bridgePath, "utf-8")) as BridgePayloadM4;
}

async function hydrateFromBridge(): Promise<BridgePayloadM4> {
  const bridge = loadBridge();
  const tutorMessages: Record<string, MockTutorMessage[]> = {};
  for (const [sid, detail] of Object.entries(bridge.tutorDetails ?? {})) {
    tutorMessages[sid] = detail.messages ?? [];
  }
  for (const s of bridge.tutorSessions ?? []) {
    if (!tutorMessages[s.id]) {
      tutorMessages[s.id] = [];
    }
  }

  resetMockState({
    settings: {
      uiLang: "en-US",
      outputLang: null,
      theme: "light",
      roles: {
        main: { providerId: "prov-e2e", model: "deepseek-chat" },
      },
    },
    providers: [
      {
        id: "prov-e2e",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [
          {
            id: "deepseek-chat",
            caps: { vision: false, json: true, tools: true, reasoning: true, contextWindow: 64_000 },
          },
        ],
      },
    ],
    courses: bridge.courses ?? [],
    materials: bridge.materials ?? [],
    details: bridge.details ?? {},
    plans: bridge.plans ?? [],
    resolvedChunks: bridge.resolvedChunks ?? {},
    knowledgePoints: bridge.knowledgePoints ?? [],
    artifacts: (bridge.artifacts ?? []).map((a) =>
      "summary" in a
        ? a
        : { summary: a, contentMd: "", sectionIds: [], citations: {}, metadataJson: "{}" },
    ),
    mistakes: bridge.mistakes ?? [],
    tutorSessions: bridge.tutorSessions ?? [],
    tutorMessages,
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

afterEach(() => {
  cleanup();
});

describe("Cross-Layer M4 Rust -> Frontend E2E", () => {
  it("T3-M4-01: Material-scoped AI Tutor stream persists citations and jumps to MaterialReaderPage", async () => {
    const bridge = await hydrateFromBridge();
    const session = (bridge.tutorSessions ?? [])[0]!;
    const detail = bridge.tutorDetails?.[session.id];
    const assistantMsg = (detail?.messages ?? []).find((m) => m.role === "assistant")!;
    const citation = assistantMsg.citations[0] ?? Object.values(bridge.resolvedChunks ?? {})[0]!;

    await renderApp(`/playground?sessionId=${session.id}`);
    expect(mockInvoke).toHaveBeenCalledWith("tutor_session_get", { sessionId: session.id });
    expect(await screen.findByTestId("tutor-turn-assistant")).toBeInTheDocument();

    const citeList = await screen.findByTestId("tutor-citation-list");
    const trigger = within(citeList).getAllByTestId("citation-link-trigger")[0]!;
    expect(trigger).toHaveAttribute("data-chunk-id", citation.chunkId);
    fireEvent.click(trigger);

    await waitFor(() =>
      expect(window.location.hash).toContain(
        `#/reader/${citation.materialId}?page=${Math.max(1, citation.pageStart)}`,
      ),
    );
    expect(await screen.findByTestId("material-reader-page")).toBeInTheDocument();
  });

  it("T4-M4-01: Contextual AI Tutor grounded session renders citations and navigates into reader", async () => {
    const bridge = await hydrateFromBridge();
    const session = (bridge.tutorSessions ?? [])[0]!;
    const targetMatId =
      session.materialId ?? session.scopeId ?? (bridge.extra?.primaryMaterialId as string);
    const detail = bridge.tutorDetails?.[session.id];
    const assistantMsg = (detail?.messages ?? []).find((m) => m.role === "assistant")!;
    expect(assistantMsg.citations.length).toBeGreaterThanOrEqual(1);
    const citation = assistantMsg.citations[0]!;

    // Open target material reader -> launch TutorDrawer -> verify persisted material session & citation click
    await renderApp(`/reader/${targetMatId}?page=1`);
    fireEvent.click(await screen.findByTestId("reader-ask-tutor-btn"));

    const drawer = await screen.findByTestId("tutor-drawer");
    const citeList = await within(drawer).findByTestId("tutor-citation-list");
    const trigger = within(citeList).getAllByTestId("citation-link-trigger")[0]!;
    fireEvent.click(trigger);

    await waitFor(() => expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument());
    await waitFor(() =>
      expect(window.location.hash).toContain(
        `#/reader/${citation.materialId}?page=${Math.max(1, citation.pageStart)}`,
      ),
    );
    expect(await screen.findByTestId("material-reader-page")).toBeInTheDocument();
  });

  it("T4-M4-02: Mistake remediation tutor session persists and opens from MistakesPanel and Playground", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const mistake = (bridge.mistakes ?? [])[0]!;
    const session = (bridge.tutorSessions ?? []).find(
      (s) => s.mistakeId === mistake.id || (s.scopeType === "mistake" && s.scopeId === mistake.id),
    ) ?? (bridge.tutorSessions ?? [])[0]!;
    const detail = bridge.tutorDetails?.[session.id];
    const assistantMsg = (detail?.messages ?? []).find((m) => m.role === "assistant")!;

    // Verify persisted mistake-scoped tutor session in PlaygroundPage
    await renderApp(`/playground?sessionId=${session.id}`);
    expect(await screen.findByTestId("tutor-turn-assistant")).toBeInTheDocument();
    expect(screen.getByText(new RegExp(assistantMsg.content.slice(0, 24).replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))).toBeInTheDocument();

    // Verify classified mistake in MistakesPanel and TutorDrawer launch
    cleanup();
    await renderApp(`/courses/${course.id}?tab=mistakes`);
    expect(await screen.findByText(mistake.stem)).toBeInTheDocument();
    fireEvent.click(await screen.findByTestId(`mistake-ask-tutor-${mistake.id}`));
    const drawer = await screen.findByTestId("tutor-drawer");
    expect(
      await within(drawer).findByRole("button", {
        name: "Explain why I missed this problem and how to solve similar ones",
      }),
    ).toBeInTheDocument();
  });
});
