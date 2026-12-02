/**
 * Typed wrappers around Tauri commands. Keep in sync with `src-tauri/src/commands`.
 */
import { Channel, invoke } from "@tauri-apps/api/core";
import type { Lang } from "@/i18n";

export type Theme = "light" | "dark" | "system";
export type ModelRole = "main" | "reasoner" | "vision";
export type ProviderKind = "deepseek" | "openai_compatible";

export interface ModelRef {
  providerId: string;
  model: string;
}

export interface AppSettings {
  uiLang: Lang;
  /** `null` = follow UI language */
  outputLang: Lang | null;
  theme: Theme;
  roles: Partial<Record<ModelRole, ModelRef>>;
}

export interface ModelCaps {
  vision: boolean;
  json: boolean;
  tools: boolean;
  reasoning: boolean;
  contextWindow?: number | null;
}

export interface ModelInfo {
  id: string;
  caps: ModelCaps;
}

export interface ProviderView {
  id: string;
  name: string;
  kind: ProviderKind;
  baseUrl: string;
  hasKey: boolean;
  models: ModelInfo[];
}

export interface ProviderInput {
  id?: string;
  name: string;
  kind: ProviderKind;
  baseUrl: string;
  /** `undefined`/empty = keep existing key */
  apiKey?: string;
}

export interface TestResult {
  latencyMs: number;
  modelCount: number;
}

export interface AppInfo {
  version: string;
  dataDir: string;
}

export interface SidecarInfo {
  version: string;
  python: string;
}

export interface ChatMessage {
  role: "system" | "user" | "assistant";
  content: string;
}

export interface Usage {
  promptTokens: number;
  completionTokens: number;
}

export type ChatEvent =
  | { type: "delta"; content: string }
  | { type: "reasoning"; content: string }
  | { type: "done"; usage: Usage | null }
  | { type: "error"; code: string; message: string };

export interface AppError {
  code: string;
  message: string;
}

export function isAppError(e: unknown): e is AppError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

export const DEEPSEEK_BASE_URL = "https://api.deepseek.com";

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  settingsGet: () => invoke<AppSettings>("settings_get"),
  settingsSet: (settings: AppSettings) => invoke<void>("settings_set", { settings }),
  providersList: () => invoke<ProviderView[]>("providers_list"),
  providerUpsert: (input: ProviderInput) => invoke<ProviderView>("provider_upsert", { input }),
  providerDelete: (id: string) => invoke<void>("provider_delete", { id }),
  providerTest: (id: string) => invoke<TestResult>("provider_test", { id }),
  providerFetchModels: (id: string) => invoke<ModelInfo[]>("provider_fetch_models", { id }),
  providerSetModelCaps: (providerId: string, modelId: string, caps: ModelCaps) =>
    invoke<void>("provider_set_model_caps", { providerId, modelId, caps }),
  chatStart: (role: ModelRole, messages: ChatMessage[], onEvent: (e: ChatEvent) => void) => {
    const channel = new Channel<ChatEvent>();
    channel.onmessage = onEvent;
    return invoke<string>("chat_start", { role, messages, onEvent: channel });
  },
  chatCancel: (streamId: string) => invoke<void>("chat_cancel", { streamId }),
  sidecarPing: () => invoke<SidecarInfo>("sidecar_ping"),

  // M1: Courses, Materials, Reader, Search & Study Plans
  courseList: (includeImplicit = false) => invoke<Course[]>("course_list", { includeImplicit }),
  courseCreate: (title: string, description?: string | null) =>
    invoke<Course>("course_create", { title, description: description ?? null }),
  courseUpdate: (id: string, title: string, description?: string | null) =>
    invoke<Course>("course_update", { id, title, description: description ?? null }),
  courseDelete: (id: string) => invoke<void>("course_delete", { id }),
  coursePromote: (courseId: string, title: string, description?: string | null) =>
    invoke<Course>("course_promote", { courseId, title, description: description ?? null }),
  materialImport: (
    params: { path: string; courseId?: string | null; enableVision?: boolean },
    onEvent: (e: ImportEvent) => void,
  ) => {
    const channel = new Channel<ImportEvent>();
    channel.onmessage = onEvent;
    return invoke<Material>("material_import", {
      path: params.path,
      courseId: params.courseId ?? null,
      enableVision: params.enableVision,
      onEvent: channel,
    });
  },
  materialList: (params?: { courseId?: string | null; onlyImplicit?: boolean }) =>
    invoke<Material[]>("material_list", {
      courseId: params?.courseId ?? null,
      onlyImplicit: params?.onlyImplicit,
    }),
  materialGet: (id: string) => invoke<MaterialDetail>("material_get", { id }),
  materialDelete: (id: string) => invoke<void>("material_delete", { id }),
  materialMoveToCourse: (materialId: string, targetCourseId: string) =>
    invoke<Material>("material_move_to_course", { materialId, targetCourseId }),
  materialReadBytes: (id: string) => invoke<number[]>("material_read_bytes", { id }),
  materialReadSlideImage: (materialId: string, page: number) =>
    invoke<string>("material_read_slide_image", { materialId, page }),
  ragSearch: (params: {
    query: string;
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    limit?: number;
  }) =>
    invoke<SearchHit[]>("rag_search", {
      query: params.query,
      courseId: params.courseId ?? null,
      materialId: params.materialId ?? null,
      planId: params.planId ?? null,
      limit: params.limit,
    }),
  planList: () => invoke<StudyPlan[]>("plan_list"),
  planUpsert: (input: StudyPlanInput) => invoke<StudyPlan>("plan_upsert", { input }),
  planDelete: (id: string) => invoke<void>("plan_delete", { id }),
  usageSummary: (sinceMs?: number) =>
    invoke<UsageSummary>("usage_summary", { sinceMs: sinceMs ?? null }),
  providerBalance: (id: string) => invoke<DeepSeekBalance>("provider_balance", { id }),
  materialReindex: (
    params: { id: string; enableVision?: boolean },
    onEvent: (e: ImportEvent) => void,
  ) => {
    const channel = new Channel<ImportEvent>();
    channel.onmessage = onEvent;
    return invoke<Material>("material_reindex", {
      id: params.id,
      enableVision: params.enableVision,
      onEvent: channel,
    });
  },
  materialGenerateOutline: (id: string) =>
    invoke<SectionNode[]>("material_generate_outline", { id }),
};

export type MaterialKind = "pdf" | "pptx" | "docx" | "epub" | "md" | "txt" | "ppt" | "doc";
export type ParseStatus = "pending" | "parsing" | "ocr" | "embedding" | "ready" | "failed";

export interface Course {
  id: string;
  title: string;
  description: string | null;
  isImplicit: boolean;
  materialCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface Material {
  id: string;
  courseId: string;
  kind: MaterialKind;
  title: string;
  filePath: string;
  sha256: string;
  pageCount: number;
  parseStatus: ParseStatus;
  lang: string | null;
  visionUsed: boolean;
  visionSkippedReason: string | null;
  warnings: string[];
  createdAt: number;
  updatedAt: number;
}

export interface SectionNode {
  id: string;
  materialId: string;
  parentId: string | null;
  ord: number;
  level: number;
  title: string;
  pageStart: number;
  pageEnd: number;
}

export interface SlideImage {
  page: number;
  imagePath: string;
  notes: string | null;
}

export interface MaterialDetail {
  material: Material;
  sections: SectionNode[];
  slideImages: SlideImage[];
  textContent?: string | null;
}

export type ImportEvent =
  | { type: "progress"; stage: string; done: number; total: number }
  | { type: "deduplicated"; materialId: string }
  | { type: "warning"; code: string; message: string }
  | { type: "ready"; material: Material }
  | { type: "error"; code: string; message: string };

export interface SearchHit {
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

export interface StudyPlanInput {
  id?: string;
  title: string;
  goal?: string | null;
  deadline?: number | null;
  courseId?: string | null;
  materialIds: string[];
}

export interface StudyPlan {
  id: string;
  title: string;
  goal: string | null;
  deadline: number | null;
  courseId: string | null;
  materialIds: string[];
  createdAt: number;
  updatedAt: number;
}

export interface DeepSeekBalanceInfo {
  currency: string;
  totalBalance: string;
  grantedBalance: string;
  toppedUpBalance: string;
}

export interface DeepSeekBalance {
  isAvailable: boolean;
  balanceInfos: DeepSeekBalanceInfo[];
}

export interface ProviderUsageSummary {
  providerId: string;
  providerName: string;
  requests: number;
  promptTokens: number;
  completionTokens: number;
}

export interface UsageSummary {
  totalRequests: number;
  totalPromptTokens: number;
  totalCompletionTokens: number;
  todayRequests: number;
  todayPromptTokens: number;
  todayCompletionTokens: number;
  todayCostCny: number;
  totalCostCny: number;
  byProvider: ProviderUsageSummary[];
}
