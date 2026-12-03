import "@testing-library/jest-dom/vitest";
import { afterEach, beforeAll, vi } from "vitest";
import { cleanup } from "@testing-library/react";

// Polyfill jsdom APIs needed by KnowStar UI before importing app modules
if (typeof window !== "undefined" && !window.matchMedia) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
}

if (typeof window !== "undefined") {
  window.confirm = vi.fn(() => true);
}

export const mockScrollIntoView = vi.fn();
if (typeof Element !== "undefined") {
  Element.prototype.scrollIntoView = mockScrollIntoView;
}

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

if (typeof globalThis.DOMMatrix === "undefined") {
  globalThis.DOMMatrix = class DOMMatrix {} as unknown as typeof window.DOMMatrix;
}

export const mockCreateObjectURL = vi.fn(() => "blob:mock-knowstar-url");
export const mockRevokeObjectURL = vi.fn();
if (typeof URL !== "undefined") {
  URL.createObjectURL = mockCreateObjectURL;
  URL.revokeObjectURL = mockRevokeObjectURL;
}

export const mockMermaidInitialize = vi.fn();
export const mockMermaidRender = vi.fn(async (_id: string, definition: string) => {
  if (definition.includes("INVALID_MERMAID") || definition.toLowerCase().includes("syntax error")) {
    throw new Error("Mermaid syntax error");
  }
  return {
    svg: '<svg data-testid="mermaid-svg" xmlns="http://www.w3.org/2000/svg"><g /></svg>',
    bindFunctions: undefined,
  };
});
export const mockMermaidParse = vi.fn(async (definition: string) => {
  if (definition.includes("INVALID_MERMAID") || definition.toLowerCase().includes("syntax error")) {
    throw new Error("Mermaid syntax error");
  }
  return true;
});

vi.mock("mermaid", () => ({
  default: {
    initialize: mockMermaidInitialize,
    render: mockMermaidRender,
    parse: mockMermaidParse,
  },
  initialize: mockMermaidInitialize,
  render: mockMermaidRender,
  parse: mockMermaidParse,
}));

export type MockProviderKind = "deepseek" | "openai_compatible" | "anthropic" | "gemini";

// Stateful in-memory Tauri IPC mock covering M0 + M1 + M2 + M3 commands
export interface MockCourse {
  id: string;
  title: string;
  description: string | null;
  isImplicit: boolean;
  materialCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface MockMaterial {
  id: string;
  courseId: string;
  kind: "pdf" | "pptx" | "docx" | "epub" | "md" | "txt" | "ppt" | "doc";
  title: string;
  filePath: string;
  sha256: string;
  pageCount: number;
  parseStatus: "pending" | "parsing" | "ocr" | "embedding" | "ready" | "failed";
  lang: string | null;
  visionUsed: boolean;
  visionSkippedReason: string | null;
  warnings: string[];
  createdAt: number;
  updatedAt: number;
}

export interface MockMaterialDetail {
  material: MockMaterial;
  sections: Array<{
    id: string;
    materialId: string;
    parentId: string | null;
    ord: number;
    level: number;
    title: string;
    pageStart: number;
    pageEnd: number;
  }>;
  slideImages: Array<{ page: number; imagePath: string; notes: string | null }>;
  textContent?: string | null;
}

export interface MockStudyPlan {
  id: string;
  title: string;
  goal: string | null;
  deadline: number | null;
  courseId: string | null;
  materialIds: string[];
  createdAt: number;
  updatedAt: number;
}

export interface MockSearchHit {
  chunkId: string;
  materialId: string;
  materialTitle: string;
  courseId: string;
  sectionId: string;
  sectionTitle: string;
  pageStart: number;
  pageEnd: number;
  bboxJson: string | null;
  snippet: string;
  score: number;
}

export interface MockSkill {
  id: string;
  version: string;
  source: string;
  stage: string;
  scope: string[];
  name: Record<string, string>;
  description: Record<string, string>;
  params: Record<string, unknown>;
  enabled: boolean;
  outputType: string;
}

export interface MockCostEstimate {
  promptTokens: number;
  completionTokens: number;
  estimatedCostCny: number;
  currency: string;
  stepCount: number;
  roleUsed: string;
  modelUsed: string;
  isDeepseekPricing: boolean;
}

export interface MockTaskStep {
  id: string;
  taskId: string;
  stepKey: string;
  ord: number;
  title: string;
  stepKind: string;
  status: "pending" | "running" | "completed" | "failed" | "skipped" | "paused";
  promptTokens: number;
  completionTokens: number;
  attempts: number;
  errorCode: string | null;
  errorMessage: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockTaskView {
  id: string;
  kind: string;
  skillId: string | null;
  scopeKind: string;
  scopeId: string;
  title: string;
  status: "queued" | "running" | "paused" | "completed" | "failed" | "cancelled";
  totalSteps: number;
  completedSteps: number;
  progressPct: number;
  actualPromptTokens: number;
  actualCompletionTokens: number;
  actualCostCny: number;
  errorCode: string | null;
  errorMessage: string | null;
  artifactId: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockTaskDetailView {
  task: MockTaskView;
  steps: MockTaskStep[];
}

export interface MockKnowledgePointView {
  id: string;
  courseId: string;
  materialId: string | null;
  sectionId: string | null;
  title: string;
  summary: string;
  difficulty: number;
  importance: number;
  tags: string[];
  chunkIds: string[];
  prereqIds: string[];
  createdAt: number;
  updatedAt: number;
}

export interface MockArtifactSummary {
  id: string;
  courseId: string | null;
  materialId: string | null;
  planId: string | null;
  taskId: string | null;
  skillId: string;
  stage: string;
  outputType: string;
  title: string;
  outLang: string;
  detailTier: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockResolvedChunk {
  chunkId: string;
  materialId: string;
  materialTitle: string;
  sectionId: string;
  sectionTitle: string;
  pageStart: number;
  pageEnd: number;
  bboxJson: string | null;
  snippet: string;
}

export interface MockArtifactDetail {
  summary: MockArtifactSummary;
  contentMd: string;
  sectionIds: string[];
  citations: Record<string, MockResolvedChunk>;
  metadataJson: string;
}

export type MockExportFormat = "markdown" | "markdown_zip" | "docx" | "pdf";

export interface MockExportArtifactRequest {
  format: MockExportFormat;
  artifactIds: string[];
  outputPath: string;
  includeCitations: boolean;
  title?: string | null;
}

export interface MockExportResult {
  outputPath: string;
  format: MockExportFormat;
  bytesWritten: number;
  artifactCount: number;
  missingCitations: number;
  warnings: string[];
}

export interface MockExportToolsStatus {
  pandocAvailable: boolean;
  pandocPath: string | null;
  pandocVersion?: string | null;
  typstAvailable: boolean;
  typstPath: string | null;
  typstVersion?: string | null;
  fontsAvailable: boolean;
  cjkFonts?: string[];
}

export interface MockQuestion {
  id: string;
  courseId: string;
  materialId?: string | null;
  sectionId?: string | null;
  kpId: string | null;
  kpIds?: string[];
  source?: "diagnostic" | "ai" | "exam_import" | "variant" | "manual";
  kind: "mcq" | "tf" | "single_choice" | "multi_choice" | "fill_blank" | "short_answer" | "calculation" | "proof";
  difficulty: "basic" | "intermediate" | "challenge";
  stem: string;
  options: string[];
  answerKey: string;
  rubric: string | null;
  explanation?: string | null;
  tags?: string[];
  sourceTaskId?: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockAttempt {
  id: string;
  questionId: string;
  answerJson: string;
  isCorrect: boolean;
  score: number;
  maxScore?: number;
  feedback: string;
  gradingMode?: "objective" | "rubric";
  rubricBreakdown?: Array<{
    criterion: string;
    maxPoints: number;
    awardedPoints?: number | null;
    comment?: string | null;
  }>;
  mistakeId?: string | null;
  originalScore?: number | null;
  originalFeedback?: string | null;
  appealed: boolean;
  appealReason: string | null;
  appealedScore?: number | null;
  appealedFeedback?: string | null;
  appealedAt?: number | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockMistake {
  id: string;
  courseId: string;
  questionId: string | null;
  attemptId?: string | null;
  kpId: string | null;
  kpTitle?: string | null;
  status: "open" | "reviewed" | "resolved";
  errorType?: string;
  errorReason: string | null;
  diagnosis?: string | null;
  sourceImagePath: string | null;
  stem: string;
  notes?: string | null;
  answerKey?: string | null;
  explanation?: string | null;
  variantQuestionIds?: string[];
  variantCount?: number;
  createdAt: number;
  updatedAt: number;
}

export interface MockReviewCard {
  id: string;
  courseId: string;
  flashcardId?: string | null;
  kpId: string | null;
  kpTitle?: string | null;
  front: string;
  back: string;
  tags?: string[];
  state: "new" | "learning" | "review" | "relearning";
  reps: number;
  lapses?: number;
  stability: number;
  difficulty: number;
  dueAt: number;
  lastReviewAt?: number | null;
  nextIntervalsDays?: Partial<Record<1 | 2 | 3 | 4, number>> | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockFlashcard {
  id: string;
  courseId: string;
  kpId: string | null;
  kpTitle?: string | null;
  front: string;
  back: string;
  tags: string[];
  sourceTaskId: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MockKnowledgeGraphNode {
  id: string;
  title: string;
  summary?: string;
  difficulty?: number;
  importance?: number;
  masteryScore: number;
  tier?: "weak" | "learning" | "mastered";
  attemptCount?: number;
  accuracy?: number | null;
  openMistakeCount?: number;
  dueCardCount?: number;
  chunkIds?: string[];
}

export interface MockKnowledgeGraphEdge {
  fromId: string;
  toId: string;
  strength?: number;
}

export interface MockDailyTask {
  id: string;
  planId: string;
  planTitle?: string | null;
  courseId: string | null;
  kpId?: string | null;
  kpTitle?: string | null;
  stage: string;
  title: string;
  scheduledDate: string;
  ord?: number;
  completed: boolean;
  createdAt?: number;
  updatedAt?: number;
}

export interface MockState {
  settings: {
    uiLang: "zh-CN" | "en-US";
    outputLang: "zh-CN" | "en-US" | null;
    theme: "light" | "dark" | "system";
    roles: Record<string, { providerId: string; model: string }>;
    pandocPath?: string | null;
    typstPath?: string | null;
  };
  providers: Array<{
    id: string;
    name: string;
    kind: MockProviderKind;
    baseUrl: string;
    hasKey: boolean;
    models: Array<{
      id: string;
      caps: { vision: boolean; json: boolean; tools: boolean; reasoning: boolean; contextWindow?: number | null };
    }>;
  }>;
  courses: MockCourse[];
  materials: MockMaterial[];
  details: Record<string, MockMaterialDetail>;
  plans: MockStudyPlan[];
  searchHits: MockSearchHit[];
  materialBytes: Record<string, number[]>;
  slideImages: Record<string, Record<number, string>>;
  importErrorCode: string | null;
  skills: MockSkill[];
  tasks: MockTaskDetailView[];
  knowledgePoints: MockKnowledgePointView[];
  artifacts: MockArtifactDetail[];
  deletedArtifactIds: string[];
  resolvedChunks: Record<string, MockResolvedChunk>;
  exportToolsStatus: MockExportToolsStatus;
  exportedFiles: Array<{
    format: string;
    outputPath: string;
    artifactIds: string[];
    includeCitations: boolean;
    title?: string | null;
  }>;
  exportErrorCode: string | null;
  taskErrorCode: string | null;
  questions: MockQuestion[];
  attempts: MockAttempt[];
  mistakes: MockMistake[];
  reviewCards: MockReviewCard[];
  flashcards?: MockFlashcard[] | null;
  knowledgeGraph: Record<string, { nodes: MockKnowledgeGraphNode[]; edges: MockKnowledgeGraphEdge[] }>;
  todayTasks: MockDailyTask[];
  ankiExports: Array<Record<string, unknown>>;
  mindmapExports: Array<Record<string, unknown>>;
}

export function createInitialMockState(): MockState {
  return {
    settings: {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
    },
    providers: [],
    courses: [],
    materials: [],
    details: {},
    plans: [],
    searchHits: [],
    materialBytes: {},
    slideImages: {},
    importErrorCode: null,
    skills: [],
    tasks: [],
    knowledgePoints: [],
    artifacts: [],
    deletedArtifactIds: [],
    resolvedChunks: {},
    exportToolsStatus: {
      pandocAvailable: true,
      pandocPath: "pandoc",
      pandocVersion: "3.1.0",
      typstAvailable: true,
      typstPath: "typst",
      typstVersion: "0.11.0",
      fontsAvailable: true,
      cjkFonts: ["Noto Sans CJK SC"],
    },
    exportedFiles: [],
    exportErrorCode: null,
    taskErrorCode: null,
    questions: [],
    attempts: [],
    mistakes: [],
    reviewCards: [],
    flashcards: null,
    knowledgeGraph: {},
    todayTasks: [],
    ankiExports: [],
    mindmapExports: [],
  };
}

export let mockState: MockState = createInitialMockState();

export function resetMockState(patch?: Partial<MockState>): MockState {
  mockState = { ...createInitialMockState(), ...patch };
  return mockState;
}

export class MockChannel<T = unknown> {
  onmessage: ((msg: T) => void) | null = null;

  send(msg: T) {
    this.onmessage?.(msg);
  }
}

type MockEventHandler = (event: { event: string; payload: unknown }) => void;
const mockEventListeners = new Map<string, Set<MockEventHandler>>();

export function emitMockTauriEvent(event: string, payload: unknown): void {
  const listeners = mockEventListeners.get(event);
  if (!listeners) return;
  for (const fn of [...listeners]) {
    fn({ event, payload });
  }
}

export const mockDialogOpen = vi.fn(async (): Promise<string | string[] | null> => null);
export const mockDialogSave = vi.fn(async (): Promise<string | null> => null);

let seq = 1;
const nextId = (prefix: string) => `${prefix}-${seq++}`;

function syncCourseCounts() {
  for (const c of mockState.courses) {
    c.materialCount = mockState.materials.filter((m) => m.courseId === c.id).length;
  }
}

function parsePdfPageCount(raw: Uint8Array): number {
  const text = new TextDecoder("latin1").decode(raw);
  if (!text.startsWith("%PDF-")) {
    throw new Error("Invalid PDF header");
  }
  const marker = /%PAGES:(\d+)/.exec(text);
  if (marker) {
    return Math.max(1, Number.parseInt(marker[1], 10));
  }
  const pageMatches = text.match(/\/Type\s*\/Page\b(?!s)/g);
  if (pageMatches && pageMatches.length > 0) {
    return pageMatches.length;
  }
  return 5;
}

export const mockPdfRender = vi.fn(() => ({
  promise: Promise.resolve(),
  cancel: vi.fn(),
}));

export const mockPdfGetPage = vi.fn(async (pageNum: number) => ({
  pageNumber: pageNum,
  getViewport: ({ scale }: { scale: number }) => ({ width: 600 * scale, height: 800 * scale }),
  render: mockPdfRender,
}));

export const mockPdfDestroy = vi.fn(async () => {});

export const mockPdfLoad = vi.fn((raw: Uint8Array | number[]) => {
  const bytes = raw instanceof Uint8Array ? raw : new Uint8Array(raw);
  const promise = Promise.resolve().then(() => {
    const numPages = parsePdfPageCount(bytes);
    return {
      numPages,
      getPage: mockPdfGetPage,
      cleanup: vi.fn(async () => {}),
    };
  });
  return {
    promise,
    destroy: mockPdfDestroy,
  };
});

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: mockPdfLoad,
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: mockDialogOpen,
  save: mockDialogSave,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: MockEventHandler) => {
    let set = mockEventListeners.get(event);
    if (!set) {
      set = new Set();
      mockEventListeners.set(event, set);
    }
    set.add(handler);
    return () => {
      set?.delete(handler);
    };
  }),
  once: vi.fn(async (event: string, handler: MockEventHandler) => {
    let set = mockEventListeners.get(event);
    if (!set) {
      set = new Set();
      mockEventListeners.set(event, set);
    }
    const wrapper: MockEventHandler = (ev) => {
      set?.delete(wrapper);
      handler(ev);
    };
    set.add(wrapper);
    return () => {
      set?.delete(wrapper);
    };
  }),
  emit: vi.fn(async (event: string, payload?: unknown) => {
    emitMockTauriEvent(event, payload);
  }),
}));

export const mockInvoke = vi.fn(async (cmd: string, rawArgs: unknown = {}) => {
  const args = (rawArgs ?? {}) as Record<string, unknown>;
  switch (cmd) {
    case "app_info":
      return { version: "0.1.0", dataDir: "C:\\knowstar\\.mock-data" };
    case "settings_get":
      return structuredClone(mockState.settings);
    case "settings_set":
      mockState.settings = structuredClone(args.settings as MockState["settings"]);
      return undefined;
    case "providers_list":
      return structuredClone(mockState.providers);
    case "provider_upsert": {
      const input = args.input as {
        id?: string;
        name: string;
        kind: MockProviderKind;
        baseUrl: string;
        apiKey?: string;
      };
      if (input.id) {
        const existing = mockState.providers.find((p) => p.id === input.id);
        if (!existing) throw { code: "provider_not_found", message: input.id };
        existing.name = input.name;
        existing.baseUrl = input.baseUrl;
        if (input.apiKey?.trim()) existing.hasKey = true;
        return structuredClone(existing);
      }
      const created = {
        id: nextId("prov"),
        name: input.name,
        kind: input.kind,
        baseUrl: input.baseUrl,
        hasKey: Boolean(input.apiKey?.trim()),
        models: [],
      };
      mockState.providers.push(created);
      return structuredClone(created);
    }
    case "provider_delete": {
      const id = String(args.id);
      mockState.providers = mockState.providers.filter((p) => p.id !== id);
      return undefined;
    }
    case "provider_test":
      return { latencyMs: 42, modelCount: 2 };
    case "provider_fetch_models": {
      const id = String(args.id);
      const prov = mockState.providers.find((p) => p.id === id);
      if (!prov) throw { code: "provider_not_found", message: id };
      if (prov.kind === "anthropic") {
        prov.models = [
          { id: "claude-sonnet-4-5", caps: { vision: true, json: true, tools: true, reasoning: true } },
          { id: "claude-haiku-4-5", caps: { vision: true, json: true, tools: true, reasoning: false } },
        ];
      } else if (prov.kind === "gemini") {
        prov.models = [
          { id: "gemini-2.5-flash", caps: { vision: true, json: true, tools: true, reasoning: true } },
          { id: "gemini-2.5-pro", caps: { vision: true, json: true, tools: true, reasoning: true } },
        ];
      } else {
        prov.models = [
          { id: "deepseek-chat", caps: { vision: false, json: true, tools: true, reasoning: false } },
          { id: "deepseek-reasoner", caps: { vision: false, json: true, tools: true, reasoning: true } },
        ];
      }
      return structuredClone(prov.models);
    }
    case "provider_set_model_caps": {
      const prov = mockState.providers.find((p) => p.id === args.providerId);
      const model = prov?.models.find((m) => m.id === args.modelId);
      if (model) model.caps = structuredClone(args.caps as typeof model.caps);
      return undefined;
    }
    case "chat_start": {
      const streamId = nextId("stream");
      const ch = args.onEvent as MockChannel<unknown> | undefined;
      queueMicrotask(() => {
        ch?.onmessage?.({ type: "reasoning", content: "Mock thinking" });
        ch?.onmessage?.({ type: "delta", content: "Mock response " });
        ch?.onmessage?.({ type: "delta", content: "ready." });
        ch?.onmessage?.({ type: "done", usage: { promptTokens: 5, completionTokens: 4 } });
      });
      return streamId;
    }
    case "chat_cancel":
      return undefined;
    case "sidecar_ping":
      return { version: "0.1.0", python: "3.12.14" };

    // M1 IPC handlers
    case "course_list": {
      syncCourseCounts();
      const includeImplicit = Boolean(args.includeImplicit);
      return structuredClone(mockState.courses.filter((c) => includeImplicit || !c.isImplicit));
    }
    case "course_create": {
      const now = Date.now();
      const course: MockCourse = {
        id: nextId("course"),
        title: String(args.title),
        description: (args.description as string | null) ?? null,
        isImplicit: false,
        materialCount: 0,
        createdAt: now,
        updatedAt: now,
      };
      mockState.courses.push(course);
      return structuredClone(course);
    }
    case "course_update": {
      const c = mockState.courses.find((x) => x.id === args.id);
      if (!c) throw { code: "course_not_found", message: String(args.id) };
      c.title = String(args.title);
      c.description = (args.description as string | null) ?? null;
      c.updatedAt = Date.now();
      return structuredClone(c);
    }
    case "course_delete": {
      const id = String(args.id);
      const deletedMatIds = new Set(mockState.materials.filter((m) => m.courseId === id).map((m) => m.id));
      mockState.courses = mockState.courses.filter((c) => c.id !== id);
      mockState.materials = mockState.materials.filter((m) => m.courseId !== id);
      for (const mid of deletedMatIds) {
        delete mockState.details[mid];
        delete mockState.materialBytes[mid];
        delete mockState.slideImages[mid];
      }
      for (const plan of mockState.plans) {
        plan.materialIds = plan.materialIds.filter((mid) => !deletedMatIds.has(mid));
      }
      syncCourseCounts();
      return undefined;
    }
    case "course_promote": {
      const c = mockState.courses.find((x) => x.id === args.courseId);
      if (!c) throw { code: "course_not_found", message: String(args.courseId) };
      c.isImplicit = false;
      c.title = String(args.title);
      c.description = (args.description as string | null) ?? null;
      c.updatedAt = Date.now();
      return structuredClone(c);
    }
    case "material_import": {
      if (mockState.importErrorCode) {
        throw { code: mockState.importErrorCode, message: "Mocked import error" };
      }
      const p = String(args.path);
      const ext = (p.split(".").pop()?.toLowerCase() ?? "pdf") as MockMaterial["kind"];
      const now = Date.now();
      let courseId = (args.courseId as string | null) ?? null;
      if (!courseId) {
        const implicit: MockCourse = {
          id: nextId("implicit"),
          title: p.split(/[\\/]/).pop() ?? "Single File",
          description: null,
          isImplicit: true,
          materialCount: 1,
          createdAt: now,
          updatedAt: now,
        };
        mockState.courses.push(implicit);
        courseId = implicit.id;
      }
      const mat: MockMaterial = {
        id: nextId("mat"),
        courseId,
        kind: ext,
        title: p.split(/[\\/]/).pop() ?? "Material",
        filePath: p,
        sha256: "a".repeat(64),
        pageCount: 5,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: args.enableVision ? "no_vision_model" : null,
        warnings: [],
        createdAt: now,
        updatedAt: now,
      };
      mockState.materials.push(mat);
      mockState.details[mat.id] = {
        material: mat,
        sections: [
          {
            id: nextId("sec"),
            materialId: mat.id,
            parentId: null,
            ord: 0,
            level: 1,
            title: "Chapter 1",
            pageStart: 1,
            pageEnd: 5,
          },
        ],
        slideImages: ext === "pptx" ? [{ page: 1, imagePath: "slide1.png", notes: "Speaker note 1" }] : [],
        textContent: ext === "md" || ext === "txt" ? "# Sample Content\nBody text" : null,
      };
      syncCourseCounts();
      const ch = args.onEvent as MockChannel<unknown> | undefined;
      ch?.onmessage?.({ type: "ready", material: mat });
      return structuredClone(mat);
    }
    case "material_list": {
      const implicitIds = new Set(mockState.courses.filter((c) => c.isImplicit).map((c) => c.id));
      return structuredClone(
        mockState.materials.filter((m) => {
          if (args.courseId) return m.courseId === args.courseId;
          if (args.onlyImplicit) return implicitIds.has(m.courseId);
          return true;
        }),
      );
    }
    case "material_get": {
      const id = String(args.id);
      const detail = mockState.details[id];
      if (!detail) throw { code: "material_not_found", message: id };
      return structuredClone(detail);
    }
    case "material_delete": {
      const id = String(args.id);
      mockState.materials = mockState.materials.filter((m) => m.id !== id);
      delete mockState.details[id];
      delete mockState.materialBytes[id];
      delete mockState.slideImages[id];
      for (const plan of mockState.plans) {
        plan.materialIds = plan.materialIds.filter((mid) => mid !== id);
      }
      syncCourseCounts();
      return undefined;
    }
    case "material_move_to_course": {
      const mat = mockState.materials.find((m) => m.id === args.materialId);
      if (!mat) throw { code: "material_not_found", message: String(args.materialId) };
      mat.courseId = String(args.targetCourseId);
      if (mockState.details[mat.id]) {
        mockState.details[mat.id].material.courseId = mat.courseId;
      }
      syncCourseCounts();
      return structuredClone(mat);
    }
    case "material_read_bytes": {
      const id = String(args.id);
      if (mockState.materialBytes[id]) {
        return structuredClone(mockState.materialBytes[id]);
      }
      const detail = mockState.details[id];
      if (!detail) throw { code: "material_not_found", message: id };
      const pages = Math.max(1, detail.material.pageCount || 5);
      return Array.from(new TextEncoder().encode(`%PDF-1.4\n%PAGES:${pages}\n%%EOF\n`));
    }
    case "material_read_slide_image": {
      const materialId = String(args.materialId);
      const page = Number(args.page);
      const detail = mockState.details[materialId];
      if (!detail) throw { code: "material_not_found", message: materialId };
      const hasSlide = detail.slideImages.some((s) => s.page === page);
      if (!hasSlide) throw { code: "file_not_found", message: `slide ${materialId} page ${page}` };
      const custom = mockState.slideImages[materialId]?.[page];
      return (
        custom ??
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII="
      );
    }
    case "rag_search": {
      let planMats: Set<string> | null = null;
      if (args.planId) {
        const plan = mockState.plans.find((p) => p.id === args.planId);
        if (!plan) return [];
        planMats = new Set(plan.materialIds);
      }
      const query = String(args.query ?? "").trim().toLowerCase();
      const filtered = mockState.searchHits.filter((h) => {
        if (args.courseId && h.courseId !== args.courseId) return false;
        if (args.materialId && h.materialId !== args.materialId) return false;
        if (planMats && !planMats.has(h.materialId)) return false;
        if (query && !h.snippet.toLowerCase().includes(query) && !h.sectionTitle.toLowerCase().includes(query)) {
          // Allow exact token match if query words overlap
          const words = query.split(/\s+/).filter(Boolean);
          if (!words.some((w) => h.snippet.toLowerCase().includes(w) || h.sectionTitle.toLowerCase().includes(w))) {
            return false;
          }
        }
        return true;
      });
      const limit = typeof args.limit === "number" ? Math.max(1, Math.min(100, args.limit)) : 10;
      return structuredClone(filtered.slice(0, limit));
    }
    case "plan_list":
      return structuredClone(mockState.plans);
    case "plan_upsert": {
      const input = args.input as {
        id?: string;
        title: string;
        goal?: string | null;
        deadline?: number | null;
        courseId?: string | null;
        materialIds: string[];
      };
      const now = Date.now();
      if (input.id) {
        const existing = mockState.plans.find((p) => p.id === input.id);
        if (!existing) throw { code: "plan_not_found", message: input.id };
        Object.assign(existing, {
          title: input.title,
          goal: input.goal ?? null,
          deadline: input.deadline ?? null,
          courseId: input.courseId ?? null,
          materialIds: [...input.materialIds],
          updatedAt: now,
        });
        return structuredClone(existing);
      }
      const created: MockStudyPlan = {
        id: nextId("plan"),
        title: input.title,
        goal: input.goal ?? null,
        deadline: input.deadline ?? null,
        courseId: input.courseId ?? null,
        materialIds: [...input.materialIds],
        createdAt: now,
        updatedAt: now,
      };
      mockState.plans.push(created);
      return structuredClone(created);
    }
    case "plan_delete": {
      const id = String(args.id);
      mockState.plans = mockState.plans.filter((p) => p.id !== id);
      return undefined;
    }
    case "usage_summary":
      return {
        totalRequests: 0,
        totalPromptTokens: 0,
        totalCompletionTokens: 0,
        todayRequests: 0,
        todayPromptTokens: 0,
        todayCompletionTokens: 0,
        todayCostCny: 0,
        totalCostCny: 0,
        byProvider: [],
      };
    case "provider_balance":
      return {
        isAvailable: true,
        balanceInfos: [
          {
            currency: "CNY",
            totalBalance: "0.00",
            grantedBalance: "0.00",
            toppedUpBalance: "0.00",
          },
        ],
      };
    case "material_reindex": {
      const id = String(args.id);
      const found = mockState.materials.find((m) => m.id === id);
      if (!found) throw { code: "material_not_found", message: id };
      found.parseStatus = "ready";
      const onEvent = args.onEvent as MockChannel<unknown> | undefined;
      onEvent?.onmessage?.({ type: "ready", material: structuredClone(found) });
      return structuredClone(found);
    }
    case "material_generate_outline": {
      const id = String(args.id);
      const detail = mockState.details[id];
      if (!detail) throw { code: "material_not_found", message: id };
      return structuredClone(detail.sections);
    }

    // M2-B IPC handlers
    case "skill_list":
      return structuredClone(mockState.skills);
    case "skill_estimate_cost": {
      if (mockState.taskErrorCode) {
        throw { code: mockState.taskErrorCode, message: `Mocked task error: ${mockState.taskErrorCode}` };
      }
      const req = (args.req ?? args) as {
        detail?: string | null;
        sectionIds?: string[] | null;
        outLang?: string | null;
        customPrompt?: string | null;
      };
      const tier = String(req.detail ?? "standard");
      const chapters = Math.max(1, req.sectionIds?.length ?? 1);
      const mult = tier === "deep" ? 3 : tier === "brief" ? 1 : 2;
      const promptTokens = 1200 * chapters * mult;
      const completionTokens = 800 * chapters * mult;
      const estimate: MockCostEstimate = {
        promptTokens,
        completionTokens,
        estimatedCostCny: Number(((promptTokens + completionTokens) * 0.000002).toFixed(4)),
        currency: "CNY",
        stepCount: chapters + 1,
        roleUsed: tier === "deep" ? "main+reasoner" : "main",
        modelUsed: "deepseek-chat",
        isDeepseekPricing: true,
      };
      return estimate;
    }
    case "task_start_skill": {
      if (mockState.taskErrorCode) {
        throw { code: mockState.taskErrorCode, message: `Mocked task error: ${mockState.taskErrorCode}` };
      }
      const req = (args.req ?? args) as {
        skillId?: string;
        scopeKind?: string;
        scopeId?: string;
        sectionIds?: string[] | null;
        detail?: string | null;
        outLang?: string | null;
        customPrompt?: string | null;
        title?: string | null;
      };
      const now = Date.now();
      const taskId = nextId("task");
      const artifactId = nextId("art");
      const skillId = String(req.skillId ?? "ks.learn.lecture-notes");
      const scopeKind = String(req.scopeKind ?? "course");
      const scopeId = String(req.scopeId ?? "");
      const title = req.title ?? `Generated ${skillId}`;
      const stage = skillId.startsWith("ks.preview.")
        ? "preview"
        : skillId.startsWith("ks.practice.")
          ? "practice"
          : skillId.startsWith("ks.mistakes.")
            ? "mistakes"
            : skillId.startsWith("ks.review.")
              ? "review"
              : "learn";
      const task: MockTaskView = {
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
      const steps: MockTaskStep[] = [
        {
          id: nextId("step"),
          taskId,
          stepKey: "retrieve",
          ord: 0,
          title: "Retrieve evidence",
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
          id: nextId("step"),
          taskId,
          stepKey: "render",
          ord: 1,
          title: "Render output",
          stepKind: "render",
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
      mockState.tasks.push({ task, steps });
      const artifact: MockArtifactDetail = {
        summary: {
          id: artifactId,
          courseId: scopeKind === "course" ? scopeId : null,
          materialId: scopeKind === "material" ? scopeId : null,
          planId: scopeKind === "plan" ? scopeId : null,
          taskId,
          skillId,
          stage,
          outputType: "document",
          title,
          outLang: req.outLang ?? mockState.settings.outputLang ?? mockState.settings.uiLang,
          detailTier: req.detail ?? "standard",
          createdAt: now,
          updatedAt: now,
        },
        contentMd: "# Generated Lecture Notes\n\nContent ready.",
        sectionIds: [...(req.sectionIds ?? [])],
        citations: {},
        metadataJson: "{}",
      };
      mockState.artifacts.push(artifact);
      const ch = args.onEvent as MockChannel<unknown> | undefined;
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
        ch?.onmessage?.({ type: "completed", task: structuredClone(task), artifactId });
        emitMockTauriEvent("task://updated", structuredClone(task));
      });
      return structuredClone(task);
    }
    case "task_list": {
      return structuredClone(
        mockState.tasks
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
      const found = mockState.tasks.find((t) => t.task.id === taskId);
      if (!found) throw { code: "task_not_found", message: taskId };
      return structuredClone(found);
    }
    case "task_resume":
    case "task_retry_failed": {
      const taskId = String(args.taskId ?? args.id);
      const found = mockState.tasks.find((t) => t.task.id === taskId);
      if (!found) throw { code: "task_not_found", message: taskId };
      const now = Date.now();
      for (const s of found.steps) {
        if (s.status === "paused" || s.status === "failed" || s.status === "pending" || s.status === "running") {
          s.status = "completed";
          s.errorCode = null;
          s.errorMessage = null;
          s.updatedAt = now;
        }
      }
      found.task.status = "completed";
      found.task.completedSteps = found.task.totalSteps;
      found.task.progressPct = 100;
      found.task.errorCode = null;
      found.task.errorMessage = null;
      found.task.updatedAt = now;
      const ch = args.onEvent as MockChannel<unknown> | undefined;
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
      const found = mockState.tasks.find((t) => t.task.id === taskId);
      if (!found) throw { code: "task_not_found", message: taskId };
      found.task.status = "cancelled";
      found.task.updatedAt = Date.now();
      emitMockTauriEvent("task://updated", structuredClone(found.task));
      return structuredClone(found.task);
    }
    case "knowledge_points_list":
      return structuredClone(
        mockState.knowledgePoints.filter((kp) => {
          if (args.courseId && kp.courseId !== args.courseId) return false;
          if (args.materialId && kp.materialId !== args.materialId) return false;
          return true;
        }),
      );
    case "artifacts_list":
      return structuredClone(
        mockState.artifacts
          .filter((a) => !mockState.deletedArtifactIds.includes(a.summary.id))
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
      const art = mockState.artifacts.find(
        (a) => a.summary.id === artifactId && !mockState.deletedArtifactIds.includes(a.summary.id),
      );
      if (!art) throw { code: "artifact_not_found", message: artifactId };
      const citations: Record<string, MockResolvedChunk> = { ...art.citations };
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
      const art = mockState.artifacts.find(
        (a) => a.summary.id === artifactId && !mockState.deletedArtifactIds.includes(a.summary.id),
      );
      if (!art) throw { code: "artifact_not_found", message: artifactId };
      mockState.deletedArtifactIds.push(artifactId);
      art.summary.updatedAt = Date.now();
      return undefined;
    }
    case "chunks_resolve": {
      const chunkIds = (args.chunkIds as string[] | undefined) ?? [];
      const resolved: MockResolvedChunk[] = [];
      for (const cid of chunkIds) {
        if (mockState.resolvedChunks[cid]) {
          resolved.push(mockState.resolvedChunks[cid]);
        } else {
          const hit = mockState.searchHits.find((h) => h.chunkId === cid);
          if (hit) {
            resolved.push({
              chunkId: hit.chunkId,
              materialId: hit.materialId,
              materialTitle: hit.materialTitle,
              sectionId: hit.sectionId,
              sectionTitle: hit.sectionTitle,
              pageStart: hit.pageStart,
              pageEnd: hit.pageEnd,
              bboxJson: hit.bboxJson,
              snippet: hit.snippet,
            });
          }
        }
      }
      return structuredClone(resolved);
    }

    // M2-D IPC handlers
    case "export_check_tools": {
      const status = mockState.exportToolsStatus;
      return structuredClone({
        pandocAvailable: status.pandocAvailable,
        pandocPath: status.pandocPath,
        pandocVersion:
          status.pandocVersion !== undefined
            ? status.pandocVersion
            : status.pandocAvailable
              ? "3.1.0"
              : null,
        typstAvailable: status.typstAvailable,
        typstPath: status.typstPath,
        typstVersion:
          status.typstVersion !== undefined
            ? status.typstVersion
            : status.typstAvailable
              ? "0.11.0"
              : null,
        fontsAvailable: status.fontsAvailable,
        cjkFonts:
          status.cjkFonts !== undefined
            ? status.cjkFonts
            : status.fontsAvailable
              ? ["Noto Sans CJK SC"]
              : [],
      });
    }
    case "export_artifact": {
      if (mockState.exportErrorCode) {
        throw { code: mockState.exportErrorCode, message: `Mocked export error: ${mockState.exportErrorCode}` };
      }
      const req = (args.req ?? args) as {
        format: MockExportFormat | string;
        artifactIds: string[];
        outputPath: string;
        includeCitations?: boolean;
        title?: string | null;
      };
      if (req.format === "docx" && !mockState.exportToolsStatus.pandocAvailable) {
        throw { code: "export_tool_missing", message: "pandoc is not installed" };
      }
      if (req.format === "pdf" && (!mockState.exportToolsStatus.pandocAvailable || !mockState.exportToolsStatus.typstAvailable)) {
        throw { code: "export_tool_missing", message: "pandoc or typst is not installed" };
      }
      const artifactIds = [...(req.artifactIds ?? [])];
      const includeCitations = Boolean(req.includeCitations ?? true);
      const entry = {
        format: req.format,
        outputPath: req.outputPath,
        artifactIds,
        includeCitations,
        ...(req.title !== undefined ? { title: req.title } : {}),
      };
      mockState.exportedFiles.push(entry);
      const result: MockExportResult = {
        outputPath: req.outputPath,
        format: req.format as MockExportFormat,
        bytesWritten: 1024,
        artifactCount: artifactIds.length,
        missingCitations: 0,
        warnings: [],
      };
      return result;
    }

    // M3-A IPC handlers
    case "preview_prereq_check": {
      const courseId = (args.courseId as string | null) ?? "";
      const kps = mockState.knowledgePoints.filter((kp) => !courseId || kp.courseId === courseId);
      const prereqIds = new Set<string>();
      const requiredBy = new Map<string, string[]>();
      for (const kp of kps) {
        for (const pid of kp.prereqIds ?? []) {
          prereqIds.add(pid);
          const list = requiredBy.get(pid) ?? [];
          list.push(kp.id);
          requiredBy.set(pid, list);
        }
      }
      const kpById = new Map(kps.map((k) => [k.id, k]));
      const items = [...prereqIds]
        .map((pid) => kpById.get(pid))
        .filter((k): k is MockKnowledgePointView => Boolean(k))
        .map((k) => {
          const reqIds = requiredBy.get(k.id) ?? [];
          return {
            kpId: k.id,
            kpTitle: k.title,
            requiredByKpIds: reqIds,
            requiredByTitles: reqIds.map((rid) => kpById.get(rid)?.title ?? rid),
            status: "untested" as const,
            pastAttempts: 0,
            pastAccuracy: null,
            chunkIds: k.chunkIds ?? [],
          };
        });
      return {
        courseId,
        overallStatus: kps.length === 0 ? "no_kp_data" : items.length === 0 ? "ready" : "untested",
        targetKpCount: kps.length,
        masteredCount: 0,
        needsReviewCount: 0,
        untestedCount: items.length,
        items,
      };
    }
    case "questions_list": {
      const normalizeQuestion = (q: MockQuestion): MockQuestion => ({
        ...q,
        materialId: q.materialId ?? null,
        sectionId: q.sectionId ?? null,
        kpIds: q.kpIds ?? (q.kpId ? [q.kpId] : []),
        source: q.source ?? "ai",
        explanation: q.explanation ?? null,
        tags: q.tags ?? [],
        sourceTaskId: q.sourceTaskId ?? null,
      });
      return structuredClone(
        mockState.questions
          .filter((q) => {
            if (args.courseId && q.courseId !== args.courseId) return false;
            if (args.materialId && q.materialId !== args.materialId) return false;
            if (args.kpId && q.kpId !== args.kpId && !(q.kpIds ?? []).includes(String(args.kpId))) return false;
            if (args.difficulty && q.difficulty !== args.difficulty) return false;
            if (args.kind && q.kind !== args.kind) return false;
            if (args.source && (q.source ?? "ai") !== args.source) return false;
            return true;
          })
          .map(normalizeQuestion),
      );
    }
    case "question_get": {
      const questionId = String(args.questionId ?? args.id);
      const q = mockState.questions.find((item) => item.id === questionId);
      if (!q) throw { code: "question_not_found", message: questionId };
      return structuredClone({
        ...q,
        materialId: q.materialId ?? null,
        sectionId: q.sectionId ?? null,
        kpIds: q.kpIds ?? (q.kpId ? [q.kpId] : []),
        source: q.source ?? "ai",
        explanation: q.explanation ?? null,
        tags: q.tags ?? [],
        sourceTaskId: q.sourceTaskId ?? null,
      });
    }
    case "question_delete": {
      const questionId = String(args.questionId ?? args.id);
      mockState.questions = mockState.questions.filter((q) => q.id !== questionId);
      return undefined;
    }
    case "question_submit_attempt": {
      const questionId = String(args.questionId);
      const q = mockState.questions.find((item) => item.id === questionId);
      if (!q) throw { code: "question_not_found", message: questionId };
      const answerJson = String(args.answerJson ?? "");
      let extracted = answerJson;
      try {
        const parsed = JSON.parse(answerJson) as unknown;
        if (typeof parsed === "string") {
          extracted = parsed;
        } else if (parsed && typeof parsed === "object") {
          const obj = parsed as Record<string, unknown>;
          if ("selected" in obj) {
            extracted = Array.isArray(obj.selected)
              ? obj.selected.join(",")
              : String(obj.selected ?? "");
          } else if ("text" in obj) {
            extracted = String(obj.text ?? "");
          }
        }
      } catch {
        // raw string fallback
      }
      const isSubjective =
        q.kind === "short_answer" || q.kind === "calculation" || q.kind === "proof";
      const isCorrect =
        extracted.trim() === q.answerKey.trim() ||
        answerJson === q.answerKey ||
        answerJson === JSON.stringify(q.answerKey);
      const now = Date.now();
      const attemptId = nextId("att");
      let mistakeId: string | null = null;
      if (!isCorrect) {
        mistakeId = nextId("mistake");
        mockState.mistakes.push({
          id: mistakeId,
          courseId: q.courseId,
          questionId: q.id,
          attemptId,
          kpId: q.kpId,
          status: "open",
          errorType: "knowledge_gap",
          errorReason: "wrong_attempt",
          diagnosis: null,
          sourceImagePath: null,
          stem: q.stem,
          notes: null,
          answerKey: q.answerKey,
          explanation: q.explanation ?? null,
          variantQuestionIds: [],
          variantCount: 0,
          createdAt: now,
          updatedAt: now,
        });
      }
      const attempt: MockAttempt = {
        id: attemptId,
        questionId,
        answerJson,
        isCorrect,
        score: isCorrect ? 1 : 0,
        maxScore: 1,
        feedback: isCorrect ? "Correct" : `Expected ${q.answerKey}`,
        gradingMode: isSubjective ? "rubric" : "objective",
        rubricBreakdown: [],
        mistakeId,
        originalScore: isCorrect ? 1 : 0,
        originalFeedback: isCorrect ? "Correct" : `Expected ${q.answerKey}`,
        appealed: false,
        appealReason: null,
        appealedScore: null,
        appealedFeedback: null,
        appealedAt: null,
        createdAt: now,
        updatedAt: now,
      };
      mockState.attempts.push(attempt);
      return structuredClone(attempt);
    }
    case "attempt_appeal": {
      const attemptId = String(args.attemptId);
      const att = mockState.attempts.find((a) => a.id === attemptId);
      if (!att) throw { code: "attempt_not_found", message: attemptId };
      const now = Date.now();
      att.originalScore = att.originalScore ?? att.score;
      att.originalFeedback = att.originalFeedback ?? att.feedback;
      att.appealed = true;
      att.appealReason = String(args.reason ?? "");
      att.isCorrect = true;
      att.score = 1;
      att.maxScore = att.maxScore ?? 1;
      att.appealedScore = 1;
      att.appealedFeedback = "Re-graded after appeal";
      att.feedback = "Re-graded after appeal";
      att.appealedAt = now;
      att.updatedAt = now;
      return structuredClone({
        ...att,
        gradingMode: att.gradingMode ?? "rubric",
        rubricBreakdown: att.rubricBreakdown ?? [],
        mistakeId: att.mistakeId ?? null,
      });
    }
    case "attempts_list": {
      const qid = (args.questionId as string | null) ?? null;
      const cid = (args.courseId as string | null) ?? null;
      const courseQIds = cid
        ? new Set(mockState.questions.filter((q) => q.courseId === cid).map((q) => q.id))
        : null;
      return structuredClone(
        mockState.attempts
          .filter((a) => {
            if (qid && a.questionId !== qid) return false;
            if (courseQIds && !courseQIds.has(a.questionId)) return false;
            return true;
          })
          .map((a) => ({
            ...a,
            maxScore: a.maxScore ?? 1,
            gradingMode: a.gradingMode ?? "objective",
            rubricBreakdown: a.rubricBreakdown ?? [],
            mistakeId: a.mistakeId ?? null,
            originalScore: a.originalScore ?? a.score,
            originalFeedback: a.originalFeedback ?? a.feedback,
            appealedScore: a.appealedScore ?? null,
            appealedFeedback: a.appealedFeedback ?? null,
            appealedAt: a.appealedAt ?? null,
          })),
      );
    }
    case "practice_import_exam": {
      const req = (args.req ?? args) as { courseId?: string | null; filePath?: string | null };
      const now = Date.now();
      const matId = nextId("mat");
      const material: MockMaterial = {
        id: matId,
        courseId: req.courseId ?? mockState.courses[0]?.id ?? "c-1",
        kind: "pdf",
        title: "Imported Exam.pdf",
        filePath: req.filePath ?? "exam.pdf",
        sha256: "b".repeat(64),
        pageCount: 2,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: now,
        updatedAt: now,
      };
      const task: MockTaskView = {
        id: nextId("task"),
        kind: "skill",
        skillId: "ks.practice.parse-exam",
        scopeKind: "material",
        scopeId: matId,
        title: "Import Exam",
        status: "completed",
        totalSteps: 1,
        completedSteps: 1,
        progressPct: 100,
        actualPromptTokens: 100,
        actualCompletionTokens: 50,
        actualCostCny: 0.0002,
        errorCode: null,
        errorMessage: null,
        artifactId: null,
        createdAt: now,
        updatedAt: now,
      };
      return { material, task, importedCount: 0, questions: [] };
    }
    case "practice_generate": {
      if (mockState.taskErrorCode) {
        throw { code: mockState.taskErrorCode, message: `Mocked task error: ${mockState.taskErrorCode}` };
      }
      const req = (args.req ?? args) as { scopeKind?: string; scopeId?: string; title?: string | null };
      const now = Date.now();
      const taskId = nextId("task");
      const task: MockTaskView = {
        id: taskId,
        kind: "skill",
        skillId: "ks.practice.generate",
        scopeKind: String(req.scopeKind ?? "course"),
        scopeId: String(req.scopeId ?? ""),
        title: req.title ?? "Generate Practice Questions",
        status: "completed",
        totalSteps: 1,
        completedSteps: 1,
        progressPct: 100,
        actualPromptTokens: 100,
        actualCompletionTokens: 50,
        actualCostCny: 0.0002,
        errorCode: null,
        errorMessage: null,
        artifactId: null,
        createdAt: now,
        updatedAt: now,
      };
      mockState.tasks.push({ task, steps: [] });
      const ch = args.onEvent as MockChannel<unknown> | undefined;
      queueMicrotask(() => {
        ch?.onmessage?.({ type: "completed", task: structuredClone(task), artifactId: null });
        emitMockTauriEvent("task://updated", structuredClone(task));
      });
      return structuredClone(task);
    }

    // M3-B IPC handlers
    case "mistakes_list": {
      const normalizeMistake = (m: MockMistake): MockMistake => {
        const variantIds = m.variantQuestionIds ?? [];
        return {
          ...m,
          attemptId: m.attemptId ?? null,
          errorType: m.errorType ?? "knowledge_gap",
          diagnosis: m.diagnosis ?? null,
          notes: m.notes ?? null,
          variantQuestionIds: variantIds,
          variantCount: m.variantCount ?? variantIds.length,
        };
      };
      return structuredClone(
        mockState.mistakes
          .filter((m) => {
            if (args.courseId && m.courseId !== args.courseId) return false;
            if (args.status && m.status !== args.status) return false;
            if (args.errorType && (m.errorType ?? "knowledge_gap") !== args.errorType) return false;
            return true;
          })
          .map(normalizeMistake),
      );
    }
    case "mistake_get": {
      const mistakeId = String(args.mistakeId ?? args.id);
      const m = mockState.mistakes.find((item) => item.id === mistakeId);
      if (!m) throw { code: "mistake_not_found", message: mistakeId };
      return structuredClone({
        ...m,
        attemptId: m.attemptId ?? null,
        errorType: m.errorType ?? "knowledge_gap",
        diagnosis: m.diagnosis ?? null,
        notes: m.notes ?? null,
        variantQuestionIds: m.variantQuestionIds ?? [],
        variantCount: m.variantCount ?? (m.variantQuestionIds?.length ?? 0),
      });
    }
    case "mistake_read_image": {
      const mistakeId = String(args.mistakeId ?? args.id);
      const m = mockState.mistakes.find((item) => item.id === mistakeId);
      if (!m) throw { code: "mistake_not_found", message: mistakeId };
      return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    }
    case "mistake_variants_list": {
      const mistakeId = String(args.mistakeId ?? args.id);
      const m = mockState.mistakes.find((item) => item.id === mistakeId);
      if (!m) return [];
      const ids = new Set(m.variantQuestionIds ?? []);
      return structuredClone(mockState.questions.filter((q) => ids.has(q.id)));
    }
    case "mistake_create_from_image": {
      const req = (args.req ?? args) as {
        courseId?: string;
        imagePath?: string;
        sourceImagePath?: string;
        kpId?: string | null;
        notes?: string | null;
        errorReason?: string | null;
        stem?: string | null;
      };
      const now = Date.now();
      const mistake: MockMistake = {
        id: nextId("mistake"),
        courseId: String(req.courseId ?? ""),
        questionId: null,
        attemptId: null,
        kpId: req.kpId ?? null,
        status: "open",
        errorType: "knowledge_gap",
        errorReason: req.errorReason ?? null,
        diagnosis: null,
        sourceImagePath: String(req.imagePath ?? req.sourceImagePath ?? ""),
        stem: String(req.stem ?? "OCR extracted mistake problem"),
        notes: req.notes ?? null,
        variantQuestionIds: [],
        variantCount: 0,
        createdAt: now,
        updatedAt: now,
      };
      mockState.mistakes.push(mistake);
      return {
        mistake: structuredClone(mistake),
        ocrText: mistake.stem,
        visionUsed: false,
        warnings: [],
      };
    }
    case "mistake_update_status": {
      const req = (args.req ?? args) as {
        mistakeId?: string;
        id?: string;
        status?: MockMistake["status"] | null;
        notes?: string | null;
        errorType?: string | null;
        errorReason?: string | null;
        diagnosis?: string | null;
        kpId?: string | null;
      };
      const mistakeId = String(req.mistakeId ?? req.id);
      const m = mockState.mistakes.find((item) => item.id === mistakeId);
      if (!m) throw { code: "mistake_not_found", message: mistakeId };
      if (req.status) m.status = req.status;
      if (req.notes !== undefined) m.notes = req.notes;
      if (req.errorType !== undefined && req.errorType !== null) m.errorType = req.errorType;
      if (req.errorReason !== undefined) m.errorReason = req.errorReason;
      if (req.diagnosis !== undefined) m.diagnosis = req.diagnosis;
      if (req.kpId !== undefined) m.kpId = req.kpId;
      m.updatedAt = Date.now();
      return structuredClone({
        ...m,
        attemptId: m.attemptId ?? null,
        errorType: m.errorType ?? "knowledge_gap",
        diagnosis: m.diagnosis ?? null,
        notes: m.notes ?? null,
        variantQuestionIds: m.variantQuestionIds ?? [],
        variantCount: m.variantCount ?? (m.variantQuestionIds?.length ?? 0),
      });
    }
    case "mistake_classify":
    case "mistake_generate_variants": {
      const mistakeId = String(args.mistakeId);
      const now = Date.now();
      const taskId = nextId("task");
      const skillId = cmd === "mistake_classify" ? "ks.mistakes.classify" : "ks.mistakes.variant";
      if (cmd === "mistake_classify") {
        const m = mockState.mistakes.find((item) => item.id === mistakeId);
        if (m && m.status === "open") {
          m.status = "reviewed";
          m.updatedAt = now;
        }
      }
      const task: MockTaskView = {
        id: taskId,
        kind: "skill",
        skillId,
        scopeKind: "mistake",
        scopeId: mistakeId,
        title: skillId,
        status: "completed",
        totalSteps: 1,
        completedSteps: 1,
        progressPct: 100,
        actualPromptTokens: 60,
        actualCompletionTokens: 40,
        actualCostCny: 0.0001,
        errorCode: null,
        errorMessage: null,
        artifactId: null,
        createdAt: now,
        updatedAt: now,
      };
      mockState.tasks.push({ task, steps: [] });
      const ch = args.onEvent as MockChannel<unknown> | undefined;
      queueMicrotask(() => {
        ch?.onmessage?.({ type: "completed", task: structuredClone(task), artifactId: null });
        emitMockTauriEvent("task://updated", structuredClone(task));
      });
      return structuredClone(task);
    }
    case "mistake_export": {
      if (mockState.exportErrorCode) {
        throw { code: mockState.exportErrorCode, message: `Mocked export error: ${mockState.exportErrorCode}` };
      }
      const req = (args.req ?? args) as {
        format: MockExportFormat | string;
        outputPath: string;
        courseId?: string | null;
      };
      mockState.exportedFiles.push({
        format: req.format,
        outputPath: req.outputPath,
        artifactIds: [],
        includeCitations: true,
      });
      return {
        outputPath: req.outputPath,
        format: req.format as MockExportFormat,
        bytesWritten: 1024,
        artifactCount: 1,
        missingCitations: 0,
        warnings: [],
      };
    }
    case "review_due_cards": {
      if (args.limit === 0) return [];
      const now = Date.now();
      const limit = typeof args.limit === "number" ? Math.min(Math.max(1, args.limit), 200) : 50;
      const includeUpcoming = Boolean(args.includeUpcoming);
      return structuredClone(
        mockState.reviewCards
          .filter((c) => (!args.courseId || c.courseId === args.courseId) && (includeUpcoming || c.dueAt <= now))
          .slice(0, limit)
          .map((c) => ({
            ...c,
            flashcardId: c.flashcardId ?? null,
            tags: c.tags ?? [],
            lapses: c.lapses ?? 0,
            lastReviewAt: c.lastReviewAt ?? null,
            nextIntervalsDays: c.nextIntervalsDays ?? { 1: 0.01, 2: 0.5, 3: 1, 4: 4 },
          })),
      );
    }
    case "review_submit_rating": {
      const cardId = String(args.cardId);
      const rating = Number(args.rating) as 1 | 2 | 3 | 4;
      const card = mockState.reviewCards.find((c) => c.id === cardId);
      if (!card) throw { code: "review_card_not_found", message: cardId };
      const now = Date.now();
      const stateBefore = card.state;
      card.reps += 1;
      card.state = rating === 1 ? "relearning" : "review";
      card.stability = Math.max(1, card.stability * (rating >= 3 ? 2 : 0.8));
      card.dueAt = now + rating * 86_400_000;
      card.lastReviewAt = now;
      card.updatedAt = now;
      return {
        card: structuredClone({
          ...card,
          flashcardId: card.flashcardId ?? null,
          tags: card.tags ?? [],
          lapses: card.lapses ?? 0,
          nextIntervalsDays: card.nextIntervalsDays ?? { 1: 0.01, 2: 0.5, 3: 1, 4: 4 },
        }),
        logId: nextId("rlog"),
        rating,
        elapsedDays: 0,
        scheduledDays: rating,
        nextDueAt: card.dueAt,
        stateBefore,
        stateAfter: card.state,
      };
    }
    case "flashcards_list": {
      if (mockState.flashcards !== undefined && mockState.flashcards !== null) {
        return structuredClone(
          mockState.flashcards.filter((f) => !args.courseId || f.courseId === args.courseId),
        );
      }
      return structuredClone(
        mockState.reviewCards
          .filter((c) => !args.courseId || c.courseId === args.courseId)
          .map((c) => ({
            id: c.flashcardId ?? `fc-${c.id}`,
            courseId: c.courseId,
            kpId: c.kpId,
            kpTitle: c.kpTitle ?? null,
            front: c.front,
            back: c.back,
            tags: c.tags ?? [],
            sourceTaskId: null,
            createdAt: c.createdAt,
            updatedAt: c.updatedAt,
          })),
      );
    }
    case "knowledge_graph_get": {
      const courseId = String(args.courseId);
      const tierFor = (score: number): "weak" | "learning" | "mastered" =>
        score >= 0.78 ? "mastered" : score >= 0.45 ? "learning" : "weak";
      const normalizeGraph = (g: { nodes: MockKnowledgeGraphNode[]; edges: MockKnowledgeGraphEdge[] }) => ({
        courseId,
        nodes: g.nodes.map((n) => ({
          ...n,
          summary: n.summary ?? "",
          difficulty: n.difficulty ?? 3,
          importance: n.importance ?? 3,
          tier: n.tier ?? tierFor(n.masteryScore),
          attemptCount: n.attemptCount ?? 0,
          accuracy: n.accuracy ?? null,
          openMistakeCount: n.openMistakeCount ?? 0,
          dueCardCount: n.dueCardCount ?? 0,
          chunkIds: n.chunkIds ?? [],
        })),
        edges: g.edges.map((e) => ({ ...e, strength: e.strength ?? 1.0 })),
      });
      if (mockState.knowledgeGraph[courseId]) {
        return structuredClone(normalizeGraph(mockState.knowledgeGraph[courseId]));
      }
      const kps = mockState.knowledgePoints.filter((kp) => kp.courseId === courseId);
      const nodes: MockKnowledgeGraphNode[] = kps.map((kp) => ({
        id: kp.id,
        title: kp.title,
        summary: kp.summary,
        difficulty: kp.difficulty,
        importance: kp.importance,
        masteryScore: 0,
        tier: "weak",
        attemptCount: 0,
        accuracy: null,
        openMistakeCount: 0,
        dueCardCount: 0,
        chunkIds: kp.chunkIds ?? [],
      }));
      const edges: MockKnowledgeGraphEdge[] = [];
      for (const kp of kps) {
        for (const pid of kp.prereqIds) {
          edges.push({ fromId: pid, toId: kp.id, strength: 1.0 });
        }
      }
      return { courseId, nodes, edges };
    }
    case "plan_generate_schedule": {
      const planId = String(args.planId);
      const plan = mockState.plans.find((p) => p.id === planId);
      if (!plan) throw { code: "plan_not_found", message: planId };
      const now = Date.now();
      const today = new Date(now).toISOString().slice(0, 10);
      const generated: MockDailyTask[] = [
        {
          id: nextId("daily"),
          planId,
          planTitle: plan.title,
          courseId: plan.courseId,
          kpId: null,
          kpTitle: null,
          stage: "preview",
          title: `Preview: ${plan.title}`,
          scheduledDate: today,
          ord: 0,
          completed: false,
          createdAt: now,
          updatedAt: now,
        },
        {
          id: nextId("daily"),
          planId,
          planTitle: plan.title,
          courseId: plan.courseId,
          kpId: null,
          kpTitle: null,
          stage: "review",
          title: `Review: ${plan.title}`,
          scheduledDate: today,
          ord: 1,
          completed: false,
          createdAt: now,
          updatedAt: now,
        },
      ];
      mockState.todayTasks = [
        ...mockState.todayTasks.filter((t) => t.planId !== planId),
        ...generated,
      ];
      return structuredClone(generated);
    }
    case "plan_daily_tasks_list": {
      const planId = String(args.planId);
      return structuredClone(
        mockState.todayTasks
          .filter((t) => t.planId === planId)
          .map((t, i) => ({
            ...t,
            ord: t.ord ?? i,
            createdAt: t.createdAt ?? Date.now(),
            updatedAt: t.updatedAt ?? Date.now(),
          })),
      );
    }
    case "plan_daily_task_update_status": {
      const taskId = String(args.taskId);
      const task = mockState.todayTasks.find((t) => t.id === taskId);
      if (!task) throw { code: "plan_task_not_found", message: taskId };
      task.completed = Boolean(args.completed);
      task.updatedAt = Date.now();
      return structuredClone({
        ...task,
        ord: task.ord ?? 0,
        createdAt: task.createdAt ?? Date.now(),
      });
    }
    case "home_today_tasks":
      return structuredClone(
        mockState.todayTasks.map((t, i) => ({
          ...t,
          ord: t.ord ?? i,
          createdAt: t.createdAt ?? Date.now(),
          updatedAt: t.updatedAt ?? Date.now(),
        })),
      );
    case "export_anki": {
      const req = (args.req ?? args) as {
        outputPath: string;
        format?: string;
        cards?: unknown[];
        courseId?: string | null;
      };
      const cardCount = Array.isArray(req.cards) ? req.cards.length : mockState.reviewCards.length;
      const rec = { outputPath: req.outputPath, format: req.format ?? "apkg", cardCount };
      mockState.ankiExports.push(rec);
      return {
        outputPath: req.outputPath,
        format: (req.format ?? "apkg") as "apkg" | "csv",
        cardCount,
        bytesWritten: 512,
      };
    }
    case "export_mindmap": {
      const req = (args.req ?? args) as {
        format: string;
        outputPath: string;
        courseId?: string | null;
      };
      const rec = { format: req.format, outputPath: req.outputPath };
      mockState.mindmapExports.push(rec);
      const nodeCount = req.courseId && mockState.knowledgeGraph[req.courseId]
        ? mockState.knowledgeGraph[req.courseId].nodes.length + 1
        : mockState.knowledgePoints.length + 1;
      return {
        outputPath: req.outputPath,
        format: req.format as "markmap_html" | "xmind" | "opml",
        nodeCount,
        bytesWritten: 512,
      };
    }
    default:
      throw { code: "unknown", message: `Unmocked IPC command: ${cmd}` };
  }
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mockInvoke,
  Channel: MockChannel,
}));

// Initialize i18n cleanly before tests run
import { initI18n } from "@/i18n";

beforeAll(async () => {
  await initI18n("zh-CN");
});

afterEach(() => {
  cleanup();
  mockInvoke.mockClear();
  mockPdfLoad.mockClear();
  mockPdfGetPage.mockClear();
  mockPdfRender.mockClear();
  mockPdfDestroy.mockClear();
  mockScrollIntoView.mockClear();
  mockCreateObjectURL.mockClear();
  mockRevokeObjectURL.mockClear();
  mockMermaidInitialize.mockClear();
  mockMermaidRender.mockClear();
  mockMermaidParse.mockClear();
  mockDialogOpen.mockReset();
  mockDialogOpen.mockImplementation(async () => null);
  mockDialogSave.mockReset();
  mockDialogSave.mockImplementation(async () => null);
  mockEventListeners.clear();
  if (typeof window !== "undefined") {
    window.confirm = vi.fn(() => true);
    window.location.hash = "";
  }
  document.documentElement.classList.remove("dark");
  mockState.importErrorCode = null;
  mockState.exportErrorCode = null;
  mockState.taskErrorCode = null;
});
