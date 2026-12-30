import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, RouterProvider, Routes, useLocation } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ArtifactDetail,
  type ArtifactSummary,
  type CostEstimate,
  type KnowledgePointView,
  type ResolvedChunk,
  type RunSkillRequest,
  type SkillView,
  type TaskDetailView,
  type TaskEvent,
  type TaskStepView,
  type TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  emitMockTauriEvent,
  mockDialogSave,
  mockInvoke,
  mockMermaidInitialize,
  mockMermaidParse,
  mockMermaidRender,
  mockPdfGetPage,
  mockState,
  resetMockState,
  type MockChannel,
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

// Dynamic Vite globs so live M2-A (M2-02) tests run cleanly while M2-C/M2-D
// modules remain gated until implemented (excluding *.test.tsx files).
const componentMods = import.meta.glob(
  [
    "../../../apps/desktop/src/components/*.tsx",
    "!../../../apps/desktop/src/components/*.test.tsx",
  ],
  { eager: true },
) as Record<string, Record<string, unknown>>;
const featureMods = import.meta.glob(
  [
    "../../../apps/desktop/src/features/**/*.tsx",
    "!../../../apps/desktop/src/features/**/*.test.tsx",
  ],
  { eager: true },
) as Record<string, Record<string, unknown>>;

function findModule(mods: Record<string, Record<string, unknown>>, suffix: string) {
  const entry = Object.entries(mods).find(([k]) => k.endsWith(suffix));
  return entry?.[1];
}

function requireExport<T>(
  mods: Record<string, Record<string, unknown>>,
  suffix: string,
  exportName: string,
): T {
  const mod = findModule(mods, suffix);
  expect(mod, `Missing module ending with '${suffix}'`).toBeDefined();
  const value = mod?.[exportName] ?? mod?.default;
  expect(value, `Missing export '${exportName}' in '${suffix}'`).toBeDefined();
  return value as T;
}

// Local M2-B adapter enforcing 100% live `@/lib/ipc` DTO contracts without touching setup.ts.
const baseInvoke = mockInvoke.getMockImplementation()!;

interface M2Store {
  skills: SkillView[];
  tasks: TaskDetailView[];
  knowledgePoints: KnowledgePointView[];
  artifacts: ArtifactDetail[];
  deletedArtifactIds: Set<string>;
  costEstimateOverride?: Partial<CostEstimate>;
}

let m2Store: M2Store = {
  skills: [],
  tasks: [],
  knowledgePoints: [],
  artifacts: [],
  deletedArtifactIds: new Set<string>(),
};
let m2Seq = 0;

function nextM2Id(prefix: string): string {
  m2Seq += 1;
  return `${prefix}-m2-${m2Seq}`;
}

function installM2InvokeAdapter() {
  mockInvoke.mockImplementation(async (cmd: string, rawArgs?: unknown) => {
    const args = (rawArgs ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "skill_list":
        return structuredClone(m2Store.skills);
      case "skill_estimate_cost": {
        if (mockState.taskErrorCode) {
          throw {
            code: mockState.taskErrorCode,
            message: `Mocked task error: ${mockState.taskErrorCode}`,
          };
        }
        const req = (args.req ?? args) as RunSkillRequest;
        const tier = String(req.detail ?? "standard");
        const chapters = Math.max(1, req.sectionIds?.length ?? 1);
        const mult = tier === "deep" ? 3 : tier === "brief" ? 1 : 2;
        const promptTokens = 1200 * chapters * mult;
        const completionTokens = 800 * chapters * mult;
        const estimate: CostEstimate = {
          promptTokens,
          completionTokens,
          estimatedCostCny: Number(((promptTokens + completionTokens) * 0.000002).toFixed(4)),
          currency: "CNY",
          stepCount: chapters * (tier === "deep" ? 3 : 2) + 1,
          roleUsed: tier === "deep" ? "main+reasoner" : "main",
          modelUsed: tier === "deep" ? "claude-sonnet-4-5+gemini-2.5-pro" : "deepseek-chat",
          isDeepseekPricing: tier !== "deep",
          ...m2Store.costEstimateOverride,
        };
        return structuredClone(estimate);
      }
      case "task_start_skill": {
        if (mockState.taskErrorCode) {
          throw {
            code: mockState.taskErrorCode,
            message: `Mocked task error: ${mockState.taskErrorCode}`,
          };
        }
        const req = (args.req ?? args) as RunSkillRequest;
        const now = Date.now();
        const taskId = nextM2Id("task");
        const artifactId = nextM2Id("art");
        const skillId = String(req.skillId ?? "ks.learn.lecture-notes");
        const scopeKind = String(req.scopeKind ?? "course");
        const scopeId = String(req.scopeId ?? "");
        const outLang = req.outLang ?? mockState.settings.outputLang ?? mockState.settings.uiLang;
        const title = req.title?.trim() || `Generated ${skillId}`;
        const task: TaskView = {
          id: taskId,
          kind: "skill",
          skillId,
          scopeKind,
          scopeId,
          title,
          status: "completed",
          totalSteps: 2,
          completedSteps: 2,
          progressPct: 100,
          actualPromptTokens: 120,
          actualCompletionTokens: 80,
          actualCostCny: 0.0004,
          errorCode: null,
          errorMessage: null,
          artifactId,
          createdAt: now,
          updatedAt: now,
        };
        const steps: TaskStepView[] = [
          {
            id: nextM2Id("step"),
            taskId,
            stepKey: "chapters:0:ctx",
            ord: 0,
            title: "Chapter 1 (1/1)",
            stepKind: "retrieve",
            status: "completed",
            promptTokens: 0,
            completionTokens: 0,
            attempts: 1,
            errorCode: null,
            errorMessage: null,
            createdAt: now,
            updatedAt: now,
          },
          {
            id: nextM2Id("step"),
            taskId,
            stepKey: "chapters:0:draft",
            ord: 1,
            title: "Chapter 1 (1/1)",
            stepKind: "llm",
            status: "completed",
            promptTokens: 120,
            completionTokens: 80,
            attempts: 1,
            errorCode: null,
            errorMessage: null,
            createdAt: now,
            updatedAt: now,
          },
        ];
        m2Store.tasks.unshift({ task, steps });

        const summary: ArtifactSummary = {
          id: artifactId,
          courseId: scopeKind === "course" ? scopeId : "c-m2",
          materialId: scopeKind === "material" ? scopeId : null,
          planId: scopeKind === "plan" ? scopeId : null,
          taskId,
          skillId,
          stage: "learn",
          outputType: "document",
          title,
          outLang,
          detailTier: req.detail ?? "standard",
          createdAt: now,
          updatedAt: now,
        };
        const detail: ArtifactDetail = {
          summary,
          contentMd: "# Generated Lecture Notes\n\nContent ready.",
          sectionIds: req.sectionIds ?? [],
          citations: {},
          metadataJson: "{}",
        };
        m2Store.artifacts.unshift(detail);

        const ch = args.onEvent as MockChannel<TaskEvent> | undefined;
        queueMicrotask(() => {
          ch?.onmessage?.({ type: "started", task: structuredClone(task) });
          ch?.onmessage?.({
            type: "step_completed",
            taskId,
            stepId: steps[0].id,
            stepKey: steps[0].stepKey,
            completedSteps: 1,
            totalSteps: 2,
          });
          ch?.onmessage?.({
            type: "completed",
            task: structuredClone(task),
            artifactId,
          });
          emitMockTauriEvent("task://updated", structuredClone(task));
        });
        return structuredClone(task);
      }
      case "task_list": {
        return structuredClone(
          m2Store.tasks
            .map((t) => t.task)
            .filter((t) => {
              if (args.scopeKind && t.scopeKind !== args.scopeKind) return false;
              if (args.scopeId && t.scopeId !== args.scopeId) return false;
              return true;
            }),
        );
      }
      case "task_get": {
        const taskId = String(args.taskId ?? args.id);
        const found = m2Store.tasks.find((t) => t.task.id === taskId);
        if (!found) throw { code: "task_not_found", message: taskId };
        return structuredClone(found);
      }
      case "task_resume":
      case "task_retry_failed": {
        const taskId = String(args.taskId ?? args.id);
        const found = m2Store.tasks.find((t) => t.task.id === taskId);
        if (!found) throw { code: "task_not_found", message: taskId };
        for (const s of found.steps) {
          if (
            s.status === "paused" ||
            s.status === "failed" ||
            s.status === "pending" ||
            s.status === "running"
          ) {
            s.status = "completed";
            s.errorCode = null;
            s.errorMessage = null;
          }
        }
        found.task.status = "completed";
        found.task.completedSteps = found.task.totalSteps;
        found.task.progressPct = 100;
        found.task.errorCode = null;
        found.task.errorMessage = null;
        found.task.updatedAt = Date.now();
        const ch = args.onEvent as MockChannel<TaskEvent> | undefined;
        queueMicrotask(() => {
          ch?.onmessage?.({
            type: "completed",
            task: structuredClone(found.task),
            artifactId: found.task.artifactId,
          });
          emitMockTauriEvent("task://updated", structuredClone(found.task));
        });
        return structuredClone(found.task);
      }
      case "task_cancel": {
        const taskId = String(args.taskId ?? args.id);
        const found = m2Store.tasks.find((t) => t.task.id === taskId);
        if (!found) throw { code: "task_not_found", message: taskId };
        found.task.status = "cancelled";
        found.task.updatedAt = Date.now();
        emitMockTauriEvent("task://updated", structuredClone(found.task));
        return structuredClone(found.task);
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
        const citations: Record<string, ResolvedChunk> = { ...art.citations };
        const citeRe = /\[\[cite:([^|\]]+)\|/g;
        let match: RegExpExecArray | null;
        while ((match = citeRe.exec(art.contentMd)) !== null) {
          const cid = match[1];
          if (!citations[cid] && mockState.resolvedChunks[cid]) {
            citations[cid] = mockState.resolvedChunks[cid];
          }
        }
        return structuredClone({ ...art, citations });
      }
      case "artifact_delete": {
        const artifactId = String(args.artifactId ?? args.id);
        const exists = m2Store.artifacts.some((a) => a.summary.id === artifactId);
        if (!exists || m2Store.deletedArtifactIds.has(artifactId)) {
          throw { code: "artifact_not_found", message: artifactId };
        }
        m2Store.deletedArtifactIds.add(artifactId);
        return undefined;
      }
      default:
        return baseInvoke(cmd, rawArgs);
    }
  });
}

beforeEach(() => {
  m2Seq = 0;
  m2Store = {
    skills: [],
    tasks: [],
    knowledgePoints: [],
    artifacts: [],
    deletedArtifactIds: new Set<string>(),
  };
  installM2InvokeAdapter();
});

afterEach(() => {
  cleanup();
  useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__;
  mockInvoke.mockImplementation(baseInvoke);
});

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

function LocationSpy() {
  const loc = useLocation();
  return <div data-testid="location-spy">{`${loc.pathname}${loc.search}`}</div>;
}

function seedReaderMaterial(kind: "pdf" | "pptx" | "md" = "pdf") {
  const now = Date.now();
  const mat = {
    id: `mat-${kind}-m2`,
    courseId: "c-m2",
    kind,
    title: `Textbook.${kind}`,
    filePath: `C:\\data\\Textbook.${kind}`,
    sha256: "c".repeat(64),
    pageCount: kind === "pptx" ? 2 : 200,
    parseStatus: "ready" as const,
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
  };
  const sections = Array.from({ length: 5 }, (_, i) => ({
    id: `sec-${i + 1}`,
    materialId: mat.id,
    parentId: null,
    ord: i,
    level: 1,
    title: `Chapter ${i + 1}`,
    pageStart: kind === "md" && i === 1 ? 2 : i * 20 + 1,
    pageEnd: kind === "md" && i === 0 ? 1 : kind === "md" && i === 1 ? 20 : (i + 1) * 20,
  }));
  resetMockState({
    settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    courses: [
      {
        id: "c-m2",
        title: "Engineering Math",
        description: "200p textbook",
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
        sections,
        slideImages:
          kind === "pptx"
            ? [
                { page: 1, imagePath: "s1.png", notes: "Slide 1 note" },
                { page: 2, imagePath: "s2.png", notes: "Slide 2 note" },
              ]
            : [],
        textContent:
          kind === "md"
            ? "# Chapter 1\n\nAlpha\n\n# Chapter 2\n\nTarget passage on page 2."
            : null,
      },
    },
    materialBytes: {},
    resolvedChunks: {
      "chk-p3": {
        chunkId: "chk-p3",
        materialId: mat.id,
        materialTitle: mat.title,
        sectionId: "sec-1",
        sectionTitle: "Chapter 1",
        pageStart: 3,
        pageEnd: 3,
        bboxJson: JSON.stringify([{ page: 3, bbox: [40, 110, 420, 174] }]),
        snippet: "Characteristic polynomial det(A - lambda I) = 0.",
      },
      "chk-p2": {
        chunkId: "chk-p2",
        materialId: mat.id,
        materialTitle: mat.title,
        sectionId: "sec-2",
        sectionTitle: "Chapter 2",
        pageStart: 2,
        pageEnd: 2,
        bboxJson: null,
        snippet: "Target passage on page 2.",
      },
    },
  });
  return mat;
}

describe("M2-A Live Settings, Providers & Error Localization (M2-02)", () => {
  it("T1-M2-02-1: ModelSettings Anthropic & Gemini presets populate URLs, upsert, and auto-fetch models", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    fireEvent.click(await screen.findByRole("button", { name: /Add provider/ }));
    const kindSelect = screen.getByLabelText("Type") as HTMLSelectElement;

    // Select Anthropic preset
    fireEvent.change(kindSelect, { target: { value: "anthropic" } });
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("Anthropic");
    expect((screen.getByLabelText("Base URL") as HTMLInputElement).value).toBe(
      "https://api.anthropic.com",
    );
    expect(screen.getByLabelText("API key")).toHaveAttribute("placeholder", "sk-ant-...");

    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "sk-ant-live-key" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(screen.getAllByText("claude-sonnet-4-5").length).toBeGreaterThanOrEqual(1),
    );
    expect(screen.getAllByText("claude-haiku-4-5").length).toBeGreaterThanOrEqual(1);

    // Add Gemini preset
    fireEvent.click(screen.getByRole("button", { name: /Add provider/ }));
    fireEvent.change(screen.getByLabelText("Type"), { target: { value: "gemini" } });
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("Gemini");
    expect((screen.getByLabelText("Base URL") as HTMLInputElement).value).toBe(
      "https://generativelanguage.googleapis.com",
    );
    expect(screen.getByLabelText("API key")).toHaveAttribute("placeholder", "AIza...");

    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "AIza-live-key" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(screen.getAllByText("gemini-2.5-flash").length).toBeGreaterThanOrEqual(1),
    );
    expect(screen.getAllByText("gemini-2.5-pro").length).toBeGreaterThanOrEqual(1);
    expect(mockInvoke).toHaveBeenCalledWith(
      "provider_upsert",
      expect.objectContaining({
        input: expect.objectContaining({ kind: "anthropic" }),
      }),
    );
    expect(mockInvoke).toHaveBeenCalledWith(
      "provider_upsert",
      expect.objectContaining({
        input: expect.objectContaining({ kind: "gemini" }),
      }),
    );
  });

  it("T1-M2-02-2: ModelSettings displays context window badges (200K/1M) and assigns Anthropic & Gemini roles", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      providers: [
        {
          id: "prov-ant",
          name: "Anthropic",
          kind: "anthropic",
          baseUrl: "https://api.anthropic.com",
          hasKey: true,
          models: [
            {
              id: "claude-sonnet-4-5",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
            },
          ],
        },
        {
          id: "prov-gem",
          name: "Gemini",
          kind: "gemini",
          baseUrl: "https://generativelanguage.googleapis.com",
          hasKey: true,
          models: [
            {
              id: "gemini-2.5-pro",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 1_000_000 },
            },
          ],
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    expect(await screen.findByText("200K")).toBeInTheDocument();
    expect(screen.getByText("1M")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Main model"), {
      target: { value: "prov-ant::claude-sonnet-4-5" },
    });
    await waitFor(() =>
      expect(mockState.settings.roles.main).toEqual({
        providerId: "prov-ant",
        model: "claude-sonnet-4-5",
      }),
    );
    fireEvent.change(screen.getByLabelText("Reasoning model"), {
      target: { value: "prov-gem::gemini-2.5-pro" },
    });

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "settings_set",
        expect.objectContaining({
          settings: expect.objectContaining({
            roles: expect.objectContaining({
              main: { providerId: "prov-ant", model: "claude-sonnet-4-5" },
              reasoner: { providerId: "prov-gem", model: "gemini-2.5-pro" },
            }),
          }),
        }),
      ),
    );
  });

  it("T1-M2-02-3: GeneralSettings outputLang selector updates output language independently of uiLang", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=general");

    const outSelect = (await screen.findByLabelText("Generated content language")) as HTMLSelectElement;
    expect(outSelect.value).toBe("");
    fireEvent.change(outSelect, { target: { value: "zh-CN" } });

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "settings_set",
        expect.objectContaining({
          settings: expect.objectContaining({ uiLang: "en-US", outputLang: "zh-CN" }),
        }),
      ),
    );
    expect(mockState.settings.outputLang).toBe("zh-CN");
  });

  it("T1-M2-02-4: useErrorText translates rate_limited and json_invalid in en-US and zh-CN", async () => {
    function Probe({ code }: { code: string }) {
      const errorText = useErrorText();
      return <div data-testid="err">{errorText({ code, message: "detail" })}</div>;
    }

    await initI18n("en-US");
    const { rerender } = render(<Probe code="rate_limited" />);
    expect(screen.getByTestId("err").textContent).toContain("Rate limit exceeded");
    expect(screen.getByTestId("err").textContent).not.toContain("Unknown error");

    rerender(<Probe code="json_invalid" />);
    expect(screen.getByTestId("err").textContent).toContain("invalid JSON");

    await act(async () => {
      await initI18n("zh-CN");
    });
    rerender(<Probe code="rate_limited" />);
    expect(screen.getByTestId("err").textContent).toContain("请求过于频繁");
    rerender(<Probe code="json_invalid" />);
    expect(screen.getByTestId("err").textContent).toContain("JSON 格式无效");
  });

  it("T1-M2-02-5: PlaygroundPage streams output with Anthropic main and Gemini reasoner roles", async () => {
    resetMockState({
      settings: {
        uiLang: "en-US",
        outputLang: null,
        theme: "light",
        roles: {
          main: { providerId: "prov-ant", model: "claude-sonnet-4-5" },
          reasoner: { providerId: "prov-gem", model: "gemini-2.5-pro" },
        },
      },
      providers: [
        {
          id: "prov-ant",
          name: "Anthropic",
          kind: "anthropic",
          baseUrl: "https://api.anthropic.com",
          hasKey: true,
          models: [
            {
              id: "claude-sonnet-4-5",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
            },
          ],
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/playground");

    expect(await screen.findByText("claude-sonnet-4-5")).toBeInTheDocument();
    const textarea = screen.getByPlaceholderText(/Ask something/);
    fireEvent.change(textarea, { target: { value: "Verify Anthropic stream" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText(/Mock response ready\./)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "tutor_send",
      expect.objectContaining({ input: expect.objectContaining({ role: "main" }) }),
    );
  });

  it("T2-M2-02-1: Editing existing Anthropic provider with blank API key preserves existing key", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      providers: [
        {
          id: "prov-ant",
          name: "Anthropic",
          kind: "anthropic",
          baseUrl: "https://api.anthropic.com",
          hasKey: true,
          models: [
            {
              id: "claude-sonnet-4-5",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
            },
          ],
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    fireEvent.click(await screen.findByTitle("Edit"));
    expect(screen.getByLabelText("Type")).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Anthropic Renamed" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "provider_upsert",
        expect.objectContaining({
          input: expect.objectContaining({
            id: "prov-ant",
            name: "Anthropic Renamed",
            apiKey: undefined,
          }),
        }),
      ),
    );
    expect(mockState.providers[0].hasKey).toBe(true);
  });

  it("T2-M2-02-2: ProviderForm surfaces localized error when provider_upsert rejects", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    fireEvent.click(await screen.findByRole("button", { name: /Add provider/ }));
    fireEvent.change(screen.getByLabelText("Type"), { target: { value: "gemini" } });
    mockInvoke.mockRejectedValueOnce({ code: "invalid_input", message: "bad url" });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText(/Invalid input: bad url/)).toBeInTheDocument();
  });

  it("T2-M2-02-3: Capability checkbox toggle updates provider_set_model_caps and preserves contextWindow", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      providers: [
        {
          id: "prov-gem",
          name: "Gemini",
          kind: "gemini",
          baseUrl: "https://generativelanguage.googleapis.com",
          hasKey: true,
          models: [
            {
              id: "gemini-2.5-flash",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 1_000_000 },
            },
          ],
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    const box = await screen.findByLabelText("gemini-2.5-flash vision");
    fireEvent.click(box);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "provider_set_model_caps",
        expect.objectContaining({
          providerId: "prov-gem",
          modelId: "gemini-2.5-flash",
          caps: expect.objectContaining({
            vision: false,
            contextWindow: 1_000_000,
          }),
        }),
      ),
    );
  });

  it("T2-M2-02-4: Deleting provider invokes provider_delete and updates UI cleanly", async () => {
    resetMockState({
      settings: {
        uiLang: "en-US",
        outputLang: null,
        theme: "light",
        roles: { main: { providerId: "prov-ant", model: "claude-sonnet-4-5" } },
      },
      providers: [
        {
          id: "prov-ant",
          name: "Anthropic",
          kind: "anthropic",
          baseUrl: "https://api.anthropic.com",
          hasKey: true,
          models: [
            {
              id: "claude-sonnet-4-5",
              caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
            },
          ],
        },
      ],
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    fireEvent.click(await screen.findByTitle("Delete"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("provider_delete", { id: "prov-ant" }),
    );
    expect(await screen.findByText(/No providers yet/)).toBeInTheDocument();
  });

  it("T2-M2-02-5: Rapid zh-CN <-> en-US language switching updates Settings Models labels cleanly", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("en-US");
    await renderApp("/settings?tab=models");

    expect(await screen.findByText("Model providers")).toBeInTheDocument();
    const langBtn = screen.getByTitle("Switch language");
    await waitFor(() => expect(langBtn).toBeEnabled());
    fireEvent.click(langBtn);
    expect(await screen.findByText("模型服务商")).toBeInTheDocument();
    fireEvent.click(screen.getByTitle("切换语言"));
    expect(await screen.findByText("Model providers")).toBeInTheDocument();
  });
});

describe("M2-C KnowStar Doc Renderer (`DocRenderer` & `CitationLink`) (M2-09)", () => {
  it("T1-M2-09-1: DocRenderer renders GFM tables, headings, lists, and KaTeX math", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const { container } = render(
      wrapQuery(
        <DocRenderer
          content={
            "# Linear Algebra\n\n- Eigenvalues\n\n| Matrix | Det |\n|---|---|\n| I | 1 |\n\n$$\\det(A - \\lambda I) = 0$$"
          }
        />,
      ),
    );
    expect(screen.getByRole("heading", { level: 1, name: "Linear Algebra" })).toBeInTheDocument();
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(container.querySelector(".katex")).toBeTruthy();
  });

  it("T1-M2-09-2: DocRenderer renders Mermaid diagram blocks into SVG via mermaid.render", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    render(wrapQuery(<DocRenderer content={"```mermaid\ngraph TD;\n  A-->B;\n```"} />));
    await waitFor(() => expect(mockMermaidRender).toHaveBeenCalled());
    expect(await screen.findByTestId("mermaid-svg")).toBeInTheDocument();
  });

  it("T1-M2-09-3: DocRenderer renders all 5 GitHub callout alert types (NOTE, TIP, IMPORTANT, WARNING, CAUTION)", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const md = [
      "> [!NOTE]\n> Note body",
      "> [!TIP]\n> Tip body",
      "> [!IMPORTANT]\n> Important body",
      "> [!WARNING]\n> Warning body",
      "> [!CAUTION]\n> Caution body",
    ].join("\n\n");
    render(wrapQuery(<DocRenderer content={md} />));
    for (const body of ["Note body", "Tip body", "Important body", "Warning body", "Caution body"]) {
      expect(screen.getByText(body)).toBeInTheDocument();
    }
  });

  it("T1-M2-09-4: DocRenderer renders [[cite:chunkId|p.N]] as CitationLink with preview & click navigation", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/doc"]}>
          <Routes>
            <Route
              path="/doc"
              element={
                <>
                  <DocRenderer
                    content="Eigenvalue proof [[cite:chk-p3|p.3]]."
                    citations={mockState.resolvedChunks}
                  />
                  <LocationSpy />
                </>
              }
            />
            <Route path="/reader/:materialId" element={<LocationSpy />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const citeEl = await screen.findByText(/p\.3/);
    expect(citeEl).toBeInTheDocument();

    fireEvent.mouseEnter(citeEl);
    expect(
      await screen.findByText(/Characteristic polynomial det\(A - lambda I\) = 0/i),
    ).toBeInTheDocument();

    fireEvent.click(citeEl);
    await waitFor(() => {
      const loc = screen.getByTestId("location-spy").textContent ?? "";
      expect(loc).toContain(`/reader/${mat.id}`);
      expect(loc).toContain("page=3");
      expect(loc).toContain("chunkId=chk-p3");
    });
  });

  it("T1-M2-09-5: DocRenderer renders fenced ks-question preview block cleanly", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const md = '```ks-question\n{"stem":"What is det(I_3)?","options":["0","1","3"],"answer":"1"}\n```';
    render(wrapQuery(<DocRenderer content={md} />));
    const stem = screen.getByText(/What is det\(/);
    const subscript = stem.querySelector("math msub");
    expect(subscript?.querySelector("mi")).toHaveTextContent(/^I$/);
    expect(subscript?.querySelector("mn")).toHaveTextContent(/^3$/);
    expect(stem).toHaveTextContent(/\)\?$/);
    expect(stem.querySelector(".katex-error")).toBeNull();
  });

  it("T2-M2-09-1: DocRenderer handles INVALID_MERMAID error gracefully without crashing", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    render(wrapQuery(<DocRenderer content={"```mermaid\nINVALID_MERMAID\n```"} />));
    await waitFor(() => expect(mockMermaidRender).toHaveBeenCalled());
    const fallback = await screen.findByTestId("mermaid-error-fallback");
    expect(fallback).toHaveTextContent(/INVALID_MERMAID/);
    expect(fallback).toHaveTextContent(/Mermaid/i);
  });

  it("T2-M2-09-2: DocRenderer neutralizes XSS scripts and unsafe javascript: links", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const { container } = render(
      wrapQuery(
        <DocRenderer
          content={'<script>window.__xss=1</script>\n\n[Click](javascript:alert(1))\n\nSafe text'}
        />,
      ),
    );
    expect(container.querySelector("script")).toBeNull();
    expect(screen.getByText("Safe text")).toBeInTheDocument();
    expect((window as unknown as Record<string, unknown>).__xss).toBeUndefined();
  });

  it("T2-M2-09-3: DocRenderer handles empty string and unclosed code/math fences safely", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    const { rerender } = render(
      wrapQuery(
        <div data-testid="doc-host">
          <DocRenderer content="" />
        </div>,
      ),
    );
    const host = screen.getByTestId("doc-host");
    expect(host.firstElementChild).not.toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();

    rerender(
      wrapQuery(
        <div data-testid="doc-host">
          <DocRenderer content={"$$\\frac{1}{2}\nunclosed math"} />
        </div>,
      ),
    );
    expect(host.querySelector("[data-testid='doc-renderer']")).not.toBeNull();
    expect(host.textContent).toContain("unclosed math");

    rerender(
      wrapQuery(
        <div data-testid="doc-host">
          <DocRenderer content={"```ts\nconst x = 1;"} />
        </div>,
      ),
    );
    expect(screen.getByText(/const x = 1;/)).toBeInTheDocument();
    expect((host.textContent ?? "").trim().length).toBeGreaterThan(0);
  });

  it("T2-M2-09-4: CitationLink renders unresolved missing chunkId safely without throwing", async () => {
    await initI18n("en-US");
    const CitationLink = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/CitationLink.tsx",
      "CitationLink",
    );
    render(
      wrapQuery(<CitationLink chunkId="missing-chunk-id" label="p.404" resolved={undefined} />),
    );
    expect(screen.getByText(/p\.404/)).toBeInTheDocument();
  });

  it("T2-M2-09-5: DocRenderer renders malformed ks-question block safely without crash", async () => {
    await initI18n("en-US");
    const DocRenderer = requireExport<React.ComponentType<{ content: string }>>(
      componentMods,
      "/DocRenderer.tsx",
      "DocRenderer",
    );
    render(wrapQuery(<DocRenderer content={"```ks-question\n{not-valid-json\n```"} />));
    expect(screen.getByText(/not-valid-json/)).toBeInTheDocument();
  });
});

describe("M2-C Citation Jump & Reader Highlighting (M2-10)", () => {
  it("T1-M2-10-1: CitationLink resolves chunk via chunks_resolve and navigates to /reader/:materialId?page=N&chunkId=...", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    const CitationLink = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/CitationLink.tsx",
      "CitationLink",
    );
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/doc"]}>
          <Routes>
            <Route
              path="/doc"
              element={
                <>
                  <CitationLink
                    chunkId="chk-p3"
                    label="p.3"
                    resolved={mockState.resolvedChunks["chk-p3"]}
                  />
                  <LocationSpy />
                </>
              }
            />
            <Route path="/reader/:materialId" element={<LocationSpy />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const linkOrBtn = screen.getByText(/p\.3/);
    fireEvent.click(linkOrBtn);
    await waitFor(() => {
      const loc = screen.getByTestId("location-spy").textContent ?? "";
      const href = linkOrBtn.closest("a")?.getAttribute("href") ?? "";
      const combined = `${loc} ${href}`;
      expect(combined).toContain(mat.id);
      expect(combined).toContain("chunkId=chk-p3");
    });
  });

  it("T1-M2-10-2: MaterialReaderPage PDF with ?page=3&chunkId=chk-p3 jumps to page 3 and renders bbox highlight", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=3&chunkId=chk-p3`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(3));
    expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("3");
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p3"] }),
    );
    expect(await screen.findByTestId("pdf-bbox-highlight")).toBeInTheDocument();
  });

  it("T1-M2-10-3: MaterialReaderPage TextReader with ?chunkId=chk-p2 highlights cited passage", async () => {
    const mat = seedReaderMaterial("md");
    await initI18n("en-US");
    requireExport(componentMods, "/DocRenderer.tsx", "DocRenderer");
    await renderApp(`/reader/${mat.id}?page=2&chunkId=chk-p2`);

    const textReader = await screen.findByTestId("text-reader");
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p2"] }),
    );
    expect(await screen.findByTestId("active-citation-banner")).toHaveTextContent(
      /Target passage on page 2\./i,
    );
    await waitFor(() => {
      const highlight = textReader.querySelector(
        '[data-testid="text-citation-highlight"], mark, [data-citation-highlighted="true"]',
      );
      expect(highlight).not.toBeNull();
      expect(highlight!.textContent).toMatch(/Target passage/i);
    });
  });

  it("T1-M2-10-4: MaterialReaderPage SlideViewer with ?page=2&chunkId=chk-p2 opens slide 2", async () => {
    const mat = seedReaderMaterial("pptx");
    await initI18n("en-US");
    requireExport(componentMods, "/DocRenderer.tsx", "DocRenderer");
    await renderApp(`/reader/${mat.id}?page=2&chunkId=chk-p2`);

    expect(await screen.findByTestId("slide-viewer")).toBeInTheDocument();
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p2"] }),
    );
    expect(await screen.findByText("Page 2 / 2")).toBeInTheDocument();
    expect(await screen.findByTestId("active-citation-banner")).toHaveTextContent(
      /Target passage on page 2\./i,
    );
  });

  it("T1-M2-10-5: MaterialReaderPage shows active citation snippet/banner for resolved chunkId", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=3&chunkId=chk-p3`);

    const banner = await screen.findByTestId("active-citation-banner");
    expect(banner).toHaveTextContent(/Characteristic polynomial det\(A - lambda I\) = 0/i);
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalled());
  });

  it("T2-M2-10-1: MaterialReaderPage handles unknown/missing chunkId without crashing", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=2&chunkId=nonexistent-chunk`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(2));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", {
        chunkIds: ["nonexistent-chunk"],
      }),
    );
    expect(screen.queryByTestId("pdf-bbox-highlight")).toBeNull();
    expect(
      await screen.findByText(/citation.*(not found|unavailable|missing)|chunk.*unavailable/i),
    ).toBeInTheDocument();
  });

  it("T2-M2-10-2: MaterialReaderPage shows fallback when chunks_resolve returns empty for deleted chunk", async () => {
    const mat = seedReaderMaterial("pdf");
    mockState.resolvedChunks = {};
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=1&chunkId=deleted-chunk`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["deleted-chunk"] }),
    );
    expect(screen.queryByTestId("pdf-bbox-highlight")).toBeNull();
    expect(
      await screen.findByText(/citation.*(not found|unavailable|missing)|chunk.*unavailable/i),
    ).toBeInTheDocument();
  });

  it("T2-M2-10-3: MaterialReaderPage handles malformed bboxJson safely without throwing", async () => {
    const mat = seedReaderMaterial("pdf");
    mockState.resolvedChunks["chk-p3"].bboxJson = "{invalid-bbox-json";
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=3&chunkId=chk-p3`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(3));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p3"] }),
    );
    expect(screen.queryByTestId("pdf-bbox-highlight")).toBeNull();
    expect(await screen.findByTestId("active-citation-banner")).toHaveTextContent(
      /Characteristic polynomial/i,
    );
  });

  it("T2-M2-10-4: MaterialReaderPage clamps out-of-bounds ?page=999 with chunkId safely", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?page=999&chunkId=chk-p3`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(200));
    expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("200");
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p3"] }),
    );
  });

  it("T2-M2-10-5: MaterialReaderPage resolves ?chunkId=chk-p3 without ?page= param", async () => {
    const mat = seedReaderMaterial("pdf");
    await initI18n("en-US");
    requireExport(componentMods, "/CitationLink.tsx", "CitationLink");
    await renderApp(`/reader/${mat.id}?chunkId=chk-p3`);

    expect(await screen.findByTestId("pdf-canvas")).toBeInTheDocument();
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("chunks_resolve", { chunkIds: ["chk-p3"] }),
    );
    await waitFor(() => expect(mockPdfGetPage).toHaveBeenCalledWith(3));
    expect((screen.getByLabelText("Jump to page") as HTMLInputElement).value).toBe("3");
    expect(await screen.findByTestId("pdf-bbox-highlight")).toBeInTheDocument();
  });
});

describe("M2-C Generation Workspace, TaskDrawer, KPs & Artifacts (M2-11)", () => {
  const sampleSkill: SkillView = {
    id: "ks.learn.lecture-notes",
    version: "1.0.0",
    source: "builtin",
    stage: "learn",
    scope: ["material", "course"],
    name: { "en-US": "Chapter Lecture Notes", "zh-CN": "章节讲义" },
    description: { "en-US": "Generate notes", "zh-CN": "生成讲义" },
    params: {
      detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" },
    },
    enabled: true,
    outputType: "document",
  };

  it("T1-M2-11-1: Generation UI renders 200p chapter selector, 3 detail tiers, out_lang, and custom_prompt", async () => {
    seedReaderMaterial("pdf");
    m2Store.skills = [sampleSkill];
    await initI18n("en-US");
    requireExport(componentMods, "/TaskDrawer.tsx", "TaskDrawer");
    await renderApp("/courses/c-m2");

    expect(await screen.findByText(/Engineering Math/)).toBeInTheDocument();
    fireEvent.click(await screen.findByTestId("course-tab-generate"));
    fireEvent.click(await screen.findByTestId("chapters-mode-custom"));

    const ch1Box = await screen.findByRole("checkbox", { name: /Chapter 1/i });
    expect(screen.getByRole("checkbox", { name: /Chapter 3/i })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: /Chapter 5/i })).toBeInTheDocument();
    if ((ch1Box as HTMLInputElement).checked) {
      fireEvent.click(screen.getByRole("button", { name: /Clear all/i }));
    }
    fireEvent.click(screen.getByRole("checkbox", { name: /Chapter 1/i }));
    fireEvent.click(screen.getByRole("checkbox", { name: /Chapter 3/i }));

    expect(screen.getByText(/brief/i)).toBeInTheDocument();
    expect(screen.getByText(/standard/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("detail-tier-deep"));

    const outLangEl = screen.getByLabelText(/output language|language/i) as HTMLSelectElement;
    fireEvent.change(outLangEl, { target: { value: "zh-CN" } });

    const customPromptEl = screen.getByLabelText(/custom prompt|instructions/i);
    fireEvent.change(customPromptEl, { target: { value: "Focus on proofs" } });

    const genBtn = screen.getByTestId("start-generation-btn");
    fireEvent.click(genBtn);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_start_skill",
        expect.objectContaining({
          req: expect.objectContaining({
            skillId: "ks.learn.lecture-notes",
            sectionIds: ["sec-1", "sec-3"],
            detail: "deep",
            outLang: "zh-CN",
            customPrompt: "Focus on proofs",
          }),
        }),
      ),
    );
  });

  it("T1-M2-11-2: Generation UI invokes skill_estimate_cost and shows only the estimated amount", async () => {
    seedReaderMaterial("pdf");
    m2Store.skills = [sampleSkill];
    m2Store.costEstimateOverride = {
      promptTokens: 3600,
      completionTokens: 2400,
      estimatedCostCny: 0.012,
      currency: "CNY",
      stepCount: 4,
      roleUsed: "main+reasoner",
      modelUsed: "deepseek-chat",
      isDeepseekPricing: true,
    };
    await initI18n("en-US");
    requireExport(componentMods, "/TaskDrawer.tsx", "TaskDrawer");
    await renderApp("/courses/c-m2?tab=generate");

    fireEvent.click(await screen.findByTestId("detail-tier-deep"));

    const previewBtn = screen.queryByRole("button", { name: /estimate|preview cost/i });
    if (previewBtn) {
      fireEvent.click(previewBtn);
    }

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "skill_estimate_cost",
        expect.objectContaining({
          req: expect.objectContaining({
            skillId: "ks.learn.lecture-notes",
            detail: "deep",
          }),
        }),
      ),
    );
    const preview = screen.getByTestId("cost-estimate-box");
    await waitFor(() => expect(preview).toHaveTextContent(/^Estimated cost ¥0\.01$/));
    expect(preview).not.toHaveTextContent(/3600|2400|tokens|steps|deepseek-chat|main\+reasoner/i);
  });

  it("T1-M2-11-3: TaskDrawer updates live progress from task://updated events", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    m2Store.tasks = [
      {
        task: {
          id: "task-live-1",
          kind: "skill",
          skillId: "ks.learn.lecture-notes",
          scopeKind: "course",
          scopeId: "c-m2",
          title: "Live Lecture Task",
          status: "running",
          totalSteps: 4,
          completedSteps: 1,
          progressPct: 25,
          actualPromptTokens: 100,
          actualCompletionTokens: 50,
          actualCostCny: 0.001,
          errorCode: null,
          errorMessage: null,
          artifactId: null,
          createdAt: now,
          updatedAt: now,
        },
        steps: [],
      },
    ];
    await initI18n("en-US");
    const TaskDrawer = requireExport<React.ComponentType>(
      componentMods,
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {};
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "task-live-1" });
    render(wrapQuery(<TaskDrawer />));

    expect(await screen.findByTestId("task-item-task-live-1")).toHaveTextContent(/1\/4\s*\(25%\)/);
    expect(screen.getByTestId("task-drawer")).not.toHaveTextContent("75%");

    act(() => {
      emitMockTauriEvent("task://updated", {
        ...m2Store.tasks[0].task,
        completedSteps: 3,
        progressPct: 75,
      });
    });
    await waitFor(() =>
      expect(screen.getByTestId("task-item-task-live-1")).toHaveTextContent(/3\/4\s*\(75%\)/),
    );
    expect(screen.getByTestId("task-drawer")).toHaveTextContent("75%");
  });

  it("T1-M2-11-4: TaskDrawer triggers task_resume, task_retry_failed, and task_cancel actions", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    m2Store.tasks = [
      {
        task: {
          id: "task-paused",
          kind: "skill",
          skillId: "ks.learn.lecture-notes",
          scopeKind: "course",
          scopeId: "c-m2",
          title: "Paused Task",
          status: "paused",
          totalSteps: 4,
          completedSteps: 2,
          progressPct: 50,
          actualPromptTokens: 40,
          actualCompletionTokens: 20,
          actualCostCny: 0.001,
          errorCode: "task_interrupted",
          errorMessage: "Interrupted",
          artifactId: null,
          createdAt: now,
          updatedAt: now,
        },
        steps: [],
      },
      {
        task: {
          id: "task-failed",
          kind: "skill",
          skillId: "ks.learn.lecture-notes",
          scopeKind: "course",
          scopeId: "c-m2",
          title: "Failed Task",
          status: "failed",
          totalSteps: 3,
          completedSteps: 1,
          progressPct: 33,
          actualPromptTokens: 20,
          actualCompletionTokens: 10,
          actualCostCny: 0.0005,
          errorCode: "http",
          errorMessage: "HTTP 500",
          artifactId: null,
          createdAt: now - 1000,
          updatedAt: now - 1000,
        },
        steps: [
          {
            id: "step-fail-1",
            taskId: "task-failed",
            stepKey: "chapters:1:draft",
            ord: 1,
            title: "Chapter 2",
            stepKind: "llm",
            status: "failed",
            promptTokens: 0,
            completionTokens: 0,
            attempts: 1,
            errorCode: "http",
            errorMessage: "HTTP 500",
            createdAt: now - 1000,
            updatedAt: now - 1000,
          },
        ],
      },
      {
        task: {
          id: "task-running",
          kind: "skill",
          skillId: "ks.learn.lecture-notes",
          scopeKind: "course",
          scopeId: "c-m2",
          title: "Running Task",
          status: "running",
          totalSteps: 4,
          completedSteps: 1,
          progressPct: 25,
          actualPromptTokens: 20,
          actualCompletionTokens: 10,
          actualCostCny: 0.0005,
          errorCode: null,
          errorMessage: null,
          artifactId: null,
          createdAt: now - 2000,
          updatedAt: now - 2000,
        },
        steps: [],
      },
    ];
    await initI18n("en-US");
    const TaskDrawer = requireExport<React.ComponentType>(
      componentMods,
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "task-paused" });
    render(wrapQuery(<TaskDrawer />));

    fireEvent.click(await screen.findByRole("button", { name: /Resume/i }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_resume",
        expect.objectContaining({ taskId: "task-paused" }),
      ),
    );

    fireEvent.click(screen.getByTestId("task-item-task-failed"));
    fireEvent.click(await screen.findByRole("button", { name: /Retry/i }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_retry_failed",
        expect.objectContaining({ taskId: "task-failed" }),
      ),
    );

    fireEvent.click(screen.getByTestId("task-item-task-running"));
    fireEvent.click(await screen.findByRole("button", { name: /Cancel/i }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_cancel",
        expect.objectContaining({ taskId: "task-running" }),
      ),
    );
  });

  it("T1-M2-11-5: Knowledge Points and Artifacts views display generated items and support soft delete", async () => {
    seedReaderMaterial("pdf");
    const now = Date.now();
    m2Store.knowledgePoints = [
      {
        id: "kp-1",
        courseId: "c-m2",
        materialId: "mat-pdf-m2",
        sectionId: "sec-1",
        title: "Eigenvalues",
        summary: "Characteristic equation",
        difficulty: 3,
        importance: 5,
        tags: ["linear-algebra"],
        chunkIds: ["chk-p3"],
        prereqIds: [],
        createdAt: now,
        updatedAt: now,
      },
    ];
    m2Store.artifacts = [
      {
        summary: {
          id: "art-1",
          courseId: "c-m2",
          materialId: "mat-pdf-m2",
          planId: null,
          taskId: "task-1",
          skillId: "ks.learn.lecture-notes",
          stage: "learn",
          outputType: "document",
          title: "Chapter 1 Notes",
          outLang: "en-US",
          detailTier: "standard",
          createdAt: now,
          updatedAt: now,
        },
        contentMd: "# Chapter 1\n\nProof [[cite:chk-p3|p.3]].",
        sectionIds: ["sec-1"],
        citations: { "chk-p3": mockState.resolvedChunks["chk-p3"] },
        metadataJson: "{}",
      },
    ];
    await initI18n("en-US");
    requireExport(componentMods, "/DocRenderer.tsx", "DocRenderer");
    await renderApp("/courses/c-m2");

    fireEvent.click(await screen.findByTestId("course-tab-knowledgePoints"));
    expect(await screen.findByText("Eigenvalues")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("course-tab-artifacts"));
    const artTitle = await screen.findByText("Chapter 1 Notes");
    expect(artTitle).toBeInTheDocument();

    const artCard =
      artTitle.closest("[data-testid]") ?? artTitle.parentElement?.parentElement ?? document.body;
    const deleteBtn = within(artCard as HTMLElement).getByRole("button", { name: /delete/i });
    fireEvent.click(deleteBtn);
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("artifact_delete", { artifactId: "art-1" }),
    );
    await waitFor(() => expect(screen.queryByText("Chapter 1 Notes")).toBeNull());
  });

  it("T2-M2-11-1: Soft-deleted artifacts (deletedAt != null) are excluded from Artifacts list", async () => {
    seedReaderMaterial("pdf");
    const now = Date.now();
    m2Store.artifacts = [
      {
        summary: {
          id: "art-active",
          courseId: "c-m2",
          materialId: "mat-pdf-m2",
          planId: null,
          taskId: "task-a",
          skillId: "ks.learn.lecture-notes",
          stage: "learn",
          outputType: "document",
          title: "Active Lecture Notes",
          outLang: "en-US",
          detailTier: "standard",
          createdAt: now,
          updatedAt: now,
        },
        contentMd: "# Active",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      },
      {
        summary: {
          id: "art-deleted",
          courseId: "c-m2",
          materialId: "mat-pdf-m2",
          planId: null,
          taskId: "task-d",
          skillId: "ks.learn.lecture-notes",
          stage: "learn",
          outputType: "document",
          title: "Deleted Artifact Title",
          outLang: "en-US",
          detailTier: "brief",
          createdAt: now - 1000,
          updatedAt: now - 1000,
        },
        contentMd: "# Hidden",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      },
    ];
    m2Store.deletedArtifactIds.add("art-deleted");
    await initI18n("en-US");
    requireExport(componentMods, "/TaskDrawer.tsx", "TaskDrawer");
    await renderApp("/courses/c-m2?tab=artifacts");

    expect(await screen.findByText("Active Lecture Notes")).toBeInTheDocument();
    expect(screen.queryByText("Deleted Artifact Title")).toBeNull();
  });

  it("T2-M2-11-2: Empty course with zero ready materials handles generation state cleanly", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [
        {
          id: "c-empty",
          title: "Empty Course",
          description: null,
          isImplicit: false,
          materialCount: 0,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });
    m2Store.skills = [sampleSkill];
    await initI18n("en-US");
    requireExport(componentMods, "/TaskDrawer.tsx", "TaskDrawer");
    await renderApp("/courses/c-empty?tab=generate");

    expect(await screen.findByText("Empty Course")).toBeInTheDocument();
    await screen.findByTestId("generation-panel");
    const genBtn = screen.queryByTestId("start-generation-btn");
    if (genBtn) {
      expect(genBtn).toBeDisabled();
    } else {
      expect(
        await screen.findByText(/no.*ready.*material|import.*material/i),
      ).toBeInTheDocument();
    }
    expect(mockInvoke).not.toHaveBeenCalledWith("task_start_skill", expect.anything());
  });

  it("T2-M2-11-3: task_start_skill error code role_not_configured is surfaced cleanly", async () => {
    seedReaderMaterial("pdf");
    m2Store.skills = [sampleSkill];
    mockState.taskErrorCode = "role_not_configured";
    await initI18n("en-US");
    requireExport(componentMods, "/TaskDrawer.tsx", "TaskDrawer");
    await renderApp("/courses/c-m2?tab=generate");

    const genBtn = await screen.findByTestId("start-generation-btn");
    await waitFor(() => expect(genBtn).not.toBeDisabled());
    fireEvent.click(genBtn);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("task_start_skill", expect.anything()),
    );
    expect(await screen.findByTestId("generate-start-error")).toHaveTextContent(
      /No model is assigned to this role/i,
    );
  });

  it("T2-M2-11-4: TaskDrawer handles empty task list without crashing", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    m2Store.tasks = [];
    await initI18n("en-US");
    const TaskDrawer = requireExport<React.ComponentType>(
      componentMods,
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: null });
    render(wrapQuery(<TaskDrawer />));

    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("task_list", expect.anything()));
    expect(await screen.findByTestId("tasks-empty")).toHaveTextContent(
      /no (generation )?tasks|empty|暂无任务/i,
    );
    expect(screen.queryByRole("button", { name: /resume|retry|cancel/i })).toBeNull();
  });

  it("T2-M2-11-5: Generation and TaskDrawer labels localize in zh-CN and en-US", async () => {
    const now = Date.now();
    resetMockState({
      settings: { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} },
    });
    m2Store.tasks = [
      {
        task: {
          id: "task-i18n-1",
          kind: "skill",
          skillId: "ks.learn.lecture-notes",
          scopeKind: "course",
          scopeId: "c-m2",
          title: "I18n Task",
          status: "paused",
          totalSteps: 2,
          completedSteps: 1,
          progressPct: 50,
          actualPromptTokens: 10,
          actualCompletionTokens: 5,
          actualCostCny: 0.0,
          errorCode: "task_interrupted",
          errorMessage: "interrupted",
          artifactId: null,
          createdAt: now,
          updatedAt: now,
        },
        steps: [],
      },
    ];
    await initI18n("zh-CN");
    const TaskDrawer = requireExport<React.ComponentType>(
      componentMods,
      "/TaskDrawer.tsx",
      "TaskDrawer",
    );
    useTaskDrawerStore.setState({ isOpen: true, selectedTaskId: "task-i18n-1" });
    const { rerender } = render(wrapQuery(<TaskDrawer />));

    expect(await screen.findByRole("heading", { name: "后台任务" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "继续恢复" })).toBeInTheDocument();
    expect(screen.getByText(/任务在上次应用关闭时被中断/)).toBeInTheDocument();
    expect(document.body.textContent ?? "").not.toMatch(/tasks\.|errors\./);

    await act(async () => {
      await initI18n("en-US");
    });
    rerender(wrapQuery(<TaskDrawer />));
    expect(await screen.findByRole("heading", { name: "Background tasks" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Resume" })).toBeInTheDocument();
    expect(screen.getByText(/interrupted when the app closed/i)).toBeInTheDocument();
  });
});

function sampleExportArtifact(id = "art-1", title = "Notes"): ArtifactSummary {
  const now = Date.now();
  return {
    id,
    courseId: "c-m2",
    materialId: null,
    planId: null,
    taskId: "task-1",
    skillId: "ks.learn.lecture-notes",
    stage: "learn",
    outputType: "document",
    title,
    outLang: "en-US",
    detailTier: "standard",
    createdAt: now,
    updatedAt: now,
  };
}

describe("M2-D Export Modal UI & Missing-Tool Guidance (M2-15)", () => {
  it("T1-M2-15-1: ExportModal calls export_check_tools and shows pandoc & typst ready status", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      exportToolsStatus: {
        pandocAvailable: true,
        pandocPath: "pandoc",
        typstAvailable: true,
        typstPath: "typst",
        fontsAvailable: true,
      },
    });
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("export_check_tools"));
    const statusBox = await screen.findByTestId("export-tools-status");
    expect(await within(statusBox).findByText(/Pandoc ready/i)).toBeInTheDocument();
    expect(within(statusBox).getByText(/Typst ready/i)).toBeInTheDocument();
  });

  it("T1-M2-15-2: ExportModal exports Markdown (.md) via export_artifact", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\notes.md");
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    const exportBtn = await screen.findByTestId("export-submit-btn");
    fireEvent.click(exportBtn);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({ format: "markdown", artifactIds: ["art-1"] }),
        }),
      ),
    );
  });

  it("T1-M2-15-3: ExportModal exports Markdown ZIP bundle (markdown_zip)", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\notes.zip");
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    const zipOption = await screen.findByTestId("export-format-markdown_zip");
    fireEvent.click(zipOption);
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({ format: "markdown_zip" }),
        }),
      ),
    );
  });

  it("T1-M2-15-4: ExportModal exports DOCX and PDF when tools are available", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\notes.docx");
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    fireEvent.click(await screen.findByTestId("export-format-docx"));
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({ format: "docx", outputPath: "C:\\exports\\notes.docx" }),
        }),
      ),
    );

    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-output-path")).toHaveValue("C:\\exports\\notes.pdf");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({ format: "pdf", outputPath: "C:\\exports\\notes.pdf" }),
        }),
      ),
    );
  });

  it("T1-M2-15-5: ExportModal includeCitations toggle forwards boolean to export_artifact", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\notes.md");
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    const checkbox = await screen.findByTestId("export-include-citations");
    fireEvent.click(checkbox);
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({ includeCitations: false }),
        }),
      ),
    );
  });

  it("T2-M2-15-1: ExportModal shows missing-tool guidance when pandocAvailable is false", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      exportToolsStatus: {
        pandocAvailable: false,
        pandocPath: null,
        typstAvailable: true,
        typstPath: "typst",
        fontsAvailable: true,
      },
    });
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    const statusBox = await screen.findByTestId("export-tools-status");
    expect(await within(statusBox).findByText(/Pandoc not found/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("export-format-docx"));
    expect(screen.getByTestId("export-tool-missing-banner")).toHaveTextContent(
      /missing|unavailable|install/i,
    );
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();
  });

  it("T2-M2-15-2: ExportModal shows missing-tool guidance when typstAvailable is false", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      exportToolsStatus: {
        pandocAvailable: true,
        pandocPath: "pandoc",
        typstAvailable: false,
        typstPath: null,
        fontsAvailable: false,
      },
    });
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    const statusBox = await screen.findByTestId("export-tools-status");
    expect(await within(statusBox).findByText(/Typst not found/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-tool-missing-banner")).toHaveTextContent(
      /missing|unavailable|install/i,
    );
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();
  });

  it("T2-M2-15-3: ExportModal surfaces localized export_tool_missing error banner", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      exportErrorCode: "export_tool_missing",
    });
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\notes.pdf");
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    fireEvent.click(await screen.findByTestId("export-format-pdf"));
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    expect(await screen.findByTestId("export-error")).toHaveTextContent(
      /export_tool_missing|pandoc|typst/i,
    );
  });

  it("T2-M2-15-4: ExportModal skips export_artifact when save dialog is cancelled", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    mockDialogSave.mockResolvedValueOnce(null);
    await initI18n("en-US");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "Notes")]}
        />,
      ),
    );
    fireEvent.click(await screen.findByTestId("export-submit-btn"));
    await waitFor(() => expect(mockDialogSave).toHaveBeenCalledTimes(1));
    expect(mockInvoke).not.toHaveBeenCalledWith("export_artifact", expect.anything());
  });

  it("T2-M2-15-5: ExportModal localizes strings cleanly in zh-CN", async () => {
    resetMockState({
      settings: { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("zh-CN");
    const ExportModal = requireExport<React.ComponentType<Record<string, unknown>>>(
      componentMods,
      "/ExportModal.tsx",
      "ExportModal",
    );
    render(
      wrapQuery(
        <ExportModal
          isOpen={true}
          onClose={vi.fn()}
          artifacts={[sampleExportArtifact("art-1", "讲义")]}
        />,
      ),
    );
    expect(await screen.findByRole("button", { name: /导出/ })).toBeInTheDocument();
    expect(screen.getByText("导出格式")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Export$/i })).toBeNull();
    expect(document.body.textContent ?? "").not.toMatch(/export\./);
  });
});
