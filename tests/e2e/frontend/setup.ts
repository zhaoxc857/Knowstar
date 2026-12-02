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

// Stateful in-memory Tauri IPC mock covering M0 + M1 commands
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

export interface MockState {
  settings: {
    uiLang: "zh-CN" | "en-US";
    outputLang: "zh-CN" | "en-US" | null;
    theme: "light" | "dark" | "system";
    roles: Record<string, { providerId: string; model: string }>;
  };
  providers: Array<{
    id: string;
    name: string;
    kind: "deepseek" | "openai_compatible";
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
  };
}

export let mockState: MockState = createInitialMockState();

export function resetMockState(patch?: Partial<MockState>): MockState {
  mockState = { ...createInitialMockState(), ...patch };
  return mockState;
}

class MockChannel<T = unknown> {
  onmessage: ((msg: T) => void) | null = null;
}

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
  open: vi.fn(async () => null),
}));

export const mockInvoke = vi.fn(async (cmd: string, args: Record<string, unknown> = {}) => {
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
        kind: "deepseek" | "openai_compatible";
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
      prov.models = [
        { id: "deepseek-chat", caps: { vision: false, json: true, tools: true, reasoning: false } },
        { id: "deepseek-reasoner", caps: { vision: false, json: true, tools: true, reasoning: true } },
      ];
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
  if (typeof window !== "undefined") {
    window.confirm = vi.fn(() => true);
    window.location.hash = "";
  }
  document.documentElement.classList.remove("dark");
  mockState.importErrorCode = null;
});
