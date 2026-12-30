import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  type ArtifactDetail,
  type KnowledgePointView,
  type ResolvedChunk,
  type SkillView,
  type TaskDetailView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  mockInvoke,
  mockMermaidInitialize,
  mockMermaidParse,
  mockMermaidRender,
  mockPdfGetPage,
  mockState,
  resetMockState,
  type MockCourse,
  type MockExportToolsStatus,
  type MockMaterial,
  type MockMaterialDetail,
  type MockSearchHit,
  type MockStudyPlan,
} from "./setup";

vi.mock("../../../apps/desktop/node_modules/mermaid/dist/mermaid.core.mjs", () => ({
  default: {
    initialize: mockMermaidInitialize,
    render: mockMermaidRender,
    parse: mockMermaidParse,
  },
  initialize: mockMermaidInitialize,
  render: mockMermaidRender,
  parse: mockMermaidParse,
}));

const componentMods = import.meta.glob(
  [
    "../../../apps/desktop/src/components/*.tsx",
    "!../../../apps/desktop/src/components/*.test.tsx",
  ],
  { eager: true },
) as Record<string, Record<string, unknown>>;

function requireComponent<T>(suffix: string, exportName: string): T {
  const entry = Object.entries(componentMods).find(([k]) => k.endsWith(suffix));
  expect(entry, `Missing component module '${suffix}'`).toBeDefined();
  const comp = entry![1][exportName] ?? entry![1].default;
  expect(comp, `Missing export '${exportName}' in '${suffix}'`).toBeDefined();
  return comp as T;
}

interface M2BridgePayload {
  scenario: string;
  courses: MockCourse[];
  materials: MockMaterial[];
  details: Record<string, MockMaterialDetail>;
  plans: MockStudyPlan[];
  searchHits: MockSearchHit[];
  materialBytes: Record<string, number[]>;
  slideImages: Record<string, Record<number, string>>;
  skills?: SkillView[];
  tasks?: TaskDetailView[];
  knowledgePoints?: KnowledgePointView[];
  artifacts?: ArtifactDetail[];
  resolvedChunks?: Record<string, ResolvedChunk>;
  exportPaths?: Record<string, string>;
  extra: Record<string, unknown>;
}

const baseInvoke = mockInvoke.getMockImplementation()!;

let m2Store: {
  skills: SkillView[];
  tasks: TaskDetailView[];
  knowledgePoints: KnowledgePointView[];
  artifacts: ArtifactDetail[];
  deletedArtifactIds: Set<string>;
} = {
  skills: [],
  tasks: [],
  knowledgePoints: [],
  artifacts: [],
  deletedArtifactIds: new Set<string>(),
};

beforeEach(() => {
  m2Store = {
    skills: [],
    tasks: [],
    knowledgePoints: [],
    artifacts: [],
    deletedArtifactIds: new Set<string>(),
  };
  mockInvoke.mockImplementation(async (cmd: string, rawArgs?: unknown) => {
    const args = (rawArgs ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "skill_list":
        return structuredClone(m2Store.skills);
      case "task_list":
        return structuredClone(
          m2Store.tasks
            .map((t) => t.task)
            .filter((t) => {
              if (args.scopeKind && t.scopeKind !== args.scopeKind) return false;
              if (args.scopeId && t.scopeId !== args.scopeId) return false;
              return true;
            }),
        );
      case "task_get": {
        const taskId = String(args.taskId ?? args.id);
        const found = m2Store.tasks.find((t) => t.task.id === taskId);
        if (!found) throw { code: "task_not_found", message: taskId };
        return structuredClone(found);
      }
      case "knowledge_points_list":
        return structuredClone(
          m2Store.knowledgePoints.filter((kp) => {
            if (args.courseId && kp.courseId !== args.courseId) return false;
            if (args.materialId && kp.materialId !== args.materialId) return false;
            return true;
          }),
        );
      case "artifacts_list":
        return structuredClone(
          m2Store.artifacts
            .filter((a) => !m2Store.deletedArtifactIds.has(a.summary.id))
            .filter((a) => {
              if (args.courseId && a.summary.courseId !== args.courseId) return false;
              if (args.materialId && a.summary.materialId !== args.materialId) return false;
              if (args.planId && a.summary.planId !== args.planId) return false;
              if (args.stage && a.summary.stage !== args.stage) return false;
              return true;
            })
            .map((a) => a.summary),
        );
      case "artifact_get": {
        const artifactId = String(args.artifactId ?? args.id);
        const art = m2Store.artifacts.find(
          (a) => a.summary.id === artifactId && !m2Store.deletedArtifactIds.has(a.summary.id),
        );
        if (!art) throw { code: "artifact_not_found", message: artifactId };
        return structuredClone(art);
      }
      case "artifact_delete": {
        const artifactId = String(args.artifactId ?? args.id);
        if (!m2Store.artifacts.some((a) => a.summary.id === artifactId)) {
          throw { code: "artifact_not_found", message: artifactId };
        }
        m2Store.deletedArtifactIds.add(artifactId);
        return undefined;
      }
      default:
        return baseInvoke(cmd, rawArgs);
    }
  });
});

afterEach(() => {
  useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
  mockInvoke.mockImplementation(baseInvoke);
});

function loadBridge(): M2BridgePayload {
  const bridgePath = process.env.KS_E2E_BRIDGE_JSON;
  if (!bridgePath || !fs.existsSync(bridgePath)) {
    throw new Error(`KS_E2E_BRIDGE_JSON not set or missing: ${bridgePath ?? "<unset>"}`);
  }
  return JSON.parse(fs.readFileSync(bridgePath, "utf-8")) as M2BridgePayload;
}

async function hydrateFromBridge(): Promise<M2BridgePayload> {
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
    resolvedChunks: bridge.resolvedChunks ?? {},
  });
  m2Store.skills = bridge.skills ?? [];
  m2Store.tasks = bridge.tasks ?? [];
  m2Store.knowledgePoints = bridge.knowledgePoints ?? [];
  m2Store.artifacts = bridge.artifacts ?? [];
  m2Store.deletedArtifactIds = new Set<string>();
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

function wrapQuery(ui: React.ReactNode) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter>{ui}</MemoryRouter>
    </QueryClientProvider>
  );
}

describe("Cross-Layer M2 Rust -> Frontend E2E", () => {
  it("T3-M2-02: Rust extract-kp KPs hydrate Course knowledge points UI", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    expect((bridge.knowledgePoints ?? []).length).toBeGreaterThanOrEqual(2);
    requireComponent("/DocRenderer.tsx", "DocRenderer");
    await renderApp(`/courses/${course.id}?tab=knowledgePoints`);
    expect(
      await screen.findByRole("heading", { name: "Characteristic Polynomial" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("heading", { name: "Taylor Approximation" }),
    ).toBeInTheDocument();
  });

  it("T3-M2-06: Rust lecture-notes artifact renders via DocRenderer with KaTeX, Mermaid & Callouts", async () => {
    const bridge = await hydrateFromBridge();
    const art = bridge.artifacts![0];
    const DocRenderer = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const { container } = render(
      wrapQuery(<DocRenderer content={art.contentMd} citations={art.citations} />),
    );
    expect(container.querySelector(".katex")).toBeTruthy();
    await waitFor(() => expect(mockMermaidRender).toHaveBeenCalled());
    expect(screen.getByText(/Compute det\(I\)/)).toBeInTheDocument();
  });

  it("T3-M2-07: Artifact citation resolves chunk and opens Reader at cited page with bbox highlight", async () => {
    const bridge = await hydrateFromBridge();
    const mat = bridge.materials[0];
    const chunkIds = Object.keys(bridge.resolvedChunks ?? {}).sort((a, b) => {
      const ca = bridge.resolvedChunks![a];
      const cb = bridge.resolvedChunks![b];
      return ca.pageStart - cb.pageStart || a.localeCompare(b);
    });
    expect(chunkIds.length).toBeGreaterThan(0);
    const targetChunk = bridge.resolvedChunks![chunkIds[0]];
    requireComponent("/CitationLink.tsx", "CitationLink");

    await renderApp(
      `/reader/${mat.id}?page=${targetChunk.pageStart}&chunkId=${targetChunk.chunkId}`,
    );
    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(targetChunk.pageStart));
    expect(await screen.findByTestId("pdf-bbox-highlight")).toBeInTheDocument();
  });

  it("T3-M2-08: Resumed Rust task reflects completed steps cleanly in TaskDrawer", async () => {
    const bridge = await hydrateFromBridge();
    expect((bridge.tasks ?? []).length).toBeGreaterThan(0);
    const TaskDrawer = requireComponent<React.ComponentType>(
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: bridge.tasks![0]?.task.id ?? null });
    render(wrapQuery(<TaskDrawer />));
    const drawer = await screen.findByTestId("task-drawer");
    await waitFor(() => {
      expect(drawer).toHaveTextContent(/ks\.learn\.lecture-notes|Lecture/i);
      expect(drawer).toHaveTextContent(/3\s*\/\s*3|100%|Completed|completed/i);
    });
  });

  it("T3-M2-12: ExportModal displays missing-tool warning when tools unavailable", async () => {
    const bridge = await hydrateFromBridge();
    const rustStatus = (bridge.extra.missingToolsStatus ??
      bridge.extra.exportToolsStatus) as MockExportToolsStatus;
    expect(rustStatus).toBeDefined();
    expect(rustStatus.pandocAvailable && rustStatus.typstAvailable).toBe(false);
    mockState.exportToolsStatus = rustStatus;

    const art = bridge.artifacts![0];
    const ExportModal = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[art.summary]}
        />,
      ),
    );
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("export_check_tools"));
    const statusBox = await screen.findByTestId("export-tools-status");
    expect(await within(statusBox).findByText(/Pandoc not found/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("export-format-docx"));
    expect(screen.getByTestId("export-tool-missing-banner")).toHaveTextContent(
      /missing|unavailable|install/i,
    );
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();
  });

  it("T3-M2-13: Soft-deleted artifact from Rust is excluded from Frontend artifacts view", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    requireComponent("/TaskDrawer.tsx", "TaskDrawer");
    await renderApp(`/courses/${course.id}?tab=artifacts`);
    expect(await screen.findByText(/Notes T3-M2-13/)).toBeInTheDocument();
    expect(screen.queryByText("SoftDeleted")).toBeNull();
  });

  it("T4-M2-01: 200p Textbook 3-tier artifacts & citation jump render across layers", async () => {
    const bridge = await hydrateFromBridge();
    expect((bridge.artifacts ?? []).length).toBeGreaterThanOrEqual(3);
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    requireComponent("/DocRenderer.tsx", "DocRenderer");
    requireComponent("/CitationLink.tsx", "CitationLink");

    await renderApp(`/courses/${course.id}?tab=artifacts`);
    const deepTitle = await screen.findByText("200p deep");
    const deepCard = deepTitle.closest("[data-testid]") as HTMLElement;
    fireEvent.click(within(deepCard).getByRole("link", { name: /Open document/i }));

    const cite = (await screen.findAllByText(/p\.181/))[0];
    fireEvent.click(cite);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(181));
    expect(await screen.findByTestId("pdf-bbox-highlight")).toBeInTheDocument();
  });

  it("T4-M2-02: 200p Textbook crash recovery hydrates completed task with zero duplicate steps", async () => {
    const bridge = await hydrateFromBridge();
    expect(bridge.extra.zeroDuplicateCalls).toBe(true);
    const TaskDrawer = requireComponent<React.ComponentType>(
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: bridge.tasks![0]?.task.id ?? null });
    render(wrapQuery(<TaskDrawer />));
    const drawer = await screen.findByTestId("task-drawer");
    await waitFor(() => {
      expect(drawer).toHaveTextContent(/200p Crash Recovery/);
      expect(drawer).toHaveTextContent(/ks\.learn\.lecture-notes/);
      expect(drawer).toHaveTextContent(/100%|Completed|completed/i);
    });
  });

  it("T4-M2-03: Multi-provider zh-CN out_lang artifact hydrates DocRenderer and ExportModal", async () => {
    const bridge = await hydrateFromBridge();
    const art = bridge.artifacts![0];
    expect(art.summary.outLang).toBe("zh-CN");
    const DocRenderer = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const ExportModal = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <>
          <DocRenderer content={art.contentMd} citations={art.citations} />
          <ExportModal isOpen={true} onClose={vi.fn()} artifacts={[art.summary]} />
        </>,
      ),
    );
    expect(await screen.findByText(/线性代数与微积分讲义/)).toBeInTheDocument();
    expect(await screen.findByTestId("export-modal")).toBeInTheDocument();
    expect(screen.getByTestId("export-submit-btn")).toBeEnabled();
  });

  it("T4-M2-04: Resilient Doc pipeline handles missing chunkId & INVALID_MERMAID safely", async () => {
    const bridge = await hydrateFromBridge();
    const docArt = bridge.artifacts!.find((a) => a.contentMd.includes("INVALID_MERMAID"))!;
    const DocRenderer = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    render(wrapQuery(<DocRenderer content={docArt.contentMd} citations={docArt.citations} />));
    await waitFor(() => expect(mockMermaidRender).toHaveBeenCalled());
    expect(screen.getByText(/Missing cite \(unverified source\)/)).toBeInTheDocument();
    expect(screen.queryByText(/p\.99/)).not.toBeInTheDocument();
    expect(docArt.contentMd).not.toContain("nonexistent-chunk");
  });

  it("T4-M2-05: Selective chapters & soft-delete lifecycle preserves active artifact citations", async () => {
    const bridge = await hydrateFromBridge();
    expect(bridge.artifacts!.some((a) => a.summary.title === "Deleted Artifact")).toBe(false);
    const active = bridge.artifacts!.find((a) => a.summary.title === "Selected Ch 1,3,5")!;
    expect(active).toBeDefined();
    const DocRenderer = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    render(wrapQuery(<DocRenderer content={active.contentMd} citations={active.citations} />));
    expect((await screen.findAllByText(/p\.41/)).length).toBeGreaterThan(0);
  });

  it("T4-M2-06: Bilingual CJK + Math + Callouts artifact renders and maps export paths", async () => {
    const bridge = await hydrateFromBridge();
    expect(bridge.exportPaths?.markdown).toBeTruthy();
    expect(bridge.exportPaths?.markdown_zip).toBeTruthy();
    const art = bridge.artifacts![0];
    const DocRenderer = requireComponent<React.ComponentType<Record<string, unknown>>>(
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const { container } = render(
      wrapQuery(<DocRenderer content={art.contentMd} citations={art.citations} />),
    );
    expect(container.querySelector(".katex")).toBeTruthy();
    expect(screen.getByText(/特征方程/)).toBeInTheDocument();
  });
});
