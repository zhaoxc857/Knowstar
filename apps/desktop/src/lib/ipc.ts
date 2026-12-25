/**
 * Typed wrappers around Tauri commands. Keep in sync with `src-tauri/src/commands`.
 */
import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { TauriCommandName } from "@/lib/generated/commandRegistry";
import {
  exportCancelDownload,
  exportDownloadTools,
  type ExportToolDownloadProgress,
  type ExportToolName,
} from "@/lib/exportToolsIpc";
import type { Lang } from "@/i18n";

export {
  exportCancelDownload,
  exportDownloadTools,
  type ExportToolDownloadProgress,
  type ExportToolName,
};

export function invokeCommand<T>(
  cmd: TauriCommandName,
  args?: Record<string, unknown>,
): Promise<T> {
  return args === undefined ? tauriInvoke<T>(cmd) : tauriInvoke<T>(cmd, args);
}

function invoke<T>(cmd: TauriCommandName, args?: Record<string, unknown>): Promise<T> {
  return invokeCommand<T>(cmd, args);
}

export function buildKsProtocolUrl(scheme: string, path: string): string {
  const isWindows = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
  const isHttpTauriLocalhost =
    typeof window !== "undefined" &&
    window.location?.protocol === "http:" &&
    window.location?.hostname === "tauri.localhost";
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  if (isWindows || isHttpTauriLocalhost) {
    return `http://${scheme}.localhost${normalizedPath}`;
  }
  return `${scheme}://localhost${normalizedPath}`;
}

export type RawBinaryBytes = ArrayBuffer | Uint8Array | number[];

function toBinaryUint8Array(raw: RawBinaryBytes): Uint8Array {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  return new Uint8Array(raw);
}

export type Theme = "light" | "dark" | "system";
export type ThemePresetId =
  | "ios26-frost"
  | "midnight-aurora"
  | "warm-parchment"
  | "ocean-glass"
  | "nebula-amethyst"
  | "pure-minimal"
  | "custom";
export type WallpaperKind = "none" | "builtin" | "local" | "workshop";
export type WallpaperFit = "cover" | "contain" | "fill";
export type WallpaperMediaKind = "image" | "video";
export type WorkshopItemType = "video" | "scene" | "web";
export type WorkshopPlaybackMode = "native_video" | "preview_ambient_fallback";

export interface AppearanceSettings {
  themePreset: ThemePresetId;
  wallpaperKind: WallpaperKind;
  wallpaperId: string | null;
  wallpaperFit: WallpaperFit;
  glassOpacity: number;
  glassBlurPx: number;
  glassSaturatePct: number;
  wallpaperDim: number;
  wallpaperBlurPx: number;
  accentColor: string | null;
  highContrastText: boolean;
  reducedTransparency: boolean;
  workshopCustomDir?: string | null;
  wallpaperVideoMuted?: boolean;
  wallpaperPlaybackRate?: number;
}

export interface WallpaperRecord {
  id: string;
  name: string;
  filePath: string;
  mime: string;
  mediaKind?: WallpaperMediaKind;
  width: number | null;
  height: number | null;
  bytesSize: number;
  createdAt: number;
}

export interface WorkshopWallpaperItem {
  id: string;
  title: string;
  itemType?: WorkshopItemType | string;
  workshopType?: WorkshopItemType | string;
  type?: WorkshopItemType | string;
  playbackMode: WorkshopPlaybackMode;
  hasPreview?: boolean;
  preview?: string | null;
  previewPath?: string | null;
  file?: string | null;
  contentRating?: string;
  tags?: string[];
}

export interface WallpaperEngineScanResult {
  detectedDirs: string[];
  items: WorkshopWallpaperItem[];
}

export function getKsMediaUrl(
  source: "local" | "workshop",
  id: string,
  asset: "media" | "preview" = "media",
): string {
  const encodedId = encodeURIComponent(id);
  const suffix = source === "workshop" ? `/${asset}` : "";
  return buildKsProtocolUrl("ks-media", `/${source}/${encodedId}${suffix}`);
}

export type ModelRole = "main" | "reasoner" | "vision" | "fast";
export type ProviderKind = "deepseek" | "openai_compatible" | "anthropic" | "gemini" | "local" | "chatgpt";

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
  /** Optional custom path overrides for export binaries (`null`/undefined = auto-detect) */
  pandocPath?: string | null;
  typstPath?: string | null;
  onboardingCompleted?: boolean;
  obsidianVaultPath?: string | null;
  obsidianAssetsDir?: string | null;
  zoteroDataDir?: string | null;
  roleFallbacks?: Partial<Record<ModelRole, ModelRef>>;
  monthlyBudgetCny?: number | null;
  budgetHardStop?: boolean;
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
  displayName?: string;
  caps: ModelCaps;
}

export interface ProviderView {
  id: string;
  name: string;
  kind: ProviderKind;
  baseUrl: string;
  hasKey: boolean;
  models: ModelInfo[];
  chatgpt?: { email: string | null; connected: boolean; planEnabled: boolean } | null;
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
  modelsDir?: string;
  bgeM3Ready?: boolean;
  rapidocrReady?: boolean;
  rerankerReady?: boolean;
  executionProvider?: string;
  searchedModelPaths?: string[];
}

export interface SidecarProgress {
  id: number;
  stage: string;
  done: number;
  total: number;
}

export interface ModelDownloadResult {
  modelsDir: string;
  only: string;
  bgeM3Ready: boolean;
  rapidocrReady: boolean;
  files: string[];
}

export interface Usage {
  promptTokens: number;
  completionTokens: number;
}

export interface AppError {
  code: string;
  message: string;
}

export function isAppError(e: unknown): e is AppError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

export const DEEPSEEK_BASE_URL = "https://api.deepseek.com";
export const ANTHROPIC_BASE_URL = "https://api.anthropic.com";
export const GEMINI_BASE_URL = "https://generativelanguage.googleapis.com";
export const OLLAMA_BASE_URL = "http://127.0.0.1:11434/v1";
export const LM_STUDIO_BASE_URL = "http://127.0.0.1:1234/v1";
export const VLLM_BASE_URL = "http://127.0.0.1:8000/v1";
export const LLAMA_CPP_BASE_URL = "http://127.0.0.1:8080/v1";

export function isLoopbackBaseUrl(baseUrl: string): boolean {
  return /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(\/|$)/i.test(baseUrl.trim());
}

export function isProviderReady(
  provider: Pick<ProviderView, "kind" | "hasKey" | "baseUrl">,
): boolean {
  return (
    provider.hasKey ||
    provider.kind === "local" ||
    (provider.kind === "openai_compatible" && isLoopbackBaseUrl(provider.baseUrl))
  );
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  pomodoroWindowSetVisible: (visible: boolean) =>
    invoke<void>("pomodoro_window_set_visible", { visible }),
  settingsGet: () => invoke<AppSettings>("settings_get"),
  settingsSet: (settings: AppSettings) => invoke<void>("settings_set", { settings }),
  appearanceGet: () => invoke<AppearanceSettings>("appearance_get"),
  appearanceSet: (appearance: AppearanceSettings) =>
    invoke<AppearanceSettings>("appearance_set", { appearance }),
  wallpaperList: () => invoke<WallpaperRecord[]>("wallpaper_list"),
  wallpaperImport: (path: string) => invoke<WallpaperRecord>("wallpaper_import", { path }),
  wallpaperDelete: (id: string) => invoke<void>("wallpaper_delete", { id }),
  wallpaperReadBytes: (id: string): Promise<Uint8Array> =>
    invoke<RawBinaryBytes>("wallpaper_read_bytes", { id }).then(toBinaryUint8Array),
  wallpaperEngineScan: (customDir?: string | null) =>
    invoke<WallpaperEngineScanResult>("wallpaper_engine_scan", {
      customDir: customDir ?? null,
    }),
  providersList: () => invoke<ProviderView[]>("providers_list"),
  chatgptSignIn: (id?: string) => invoke<ProviderView>("chatgpt_sign_in", { id: id ?? null }),
  chatgptCancelLogin: () => invoke<void>("chatgpt_cancel_login"),
  chatgptSignOut: (id: string) => invoke<void>("chatgpt_sign_out", { id }),
  chatgptManageUsage: () => invoke<void>("chatgpt_manage_usage"),
  providerUpsert: (input: ProviderInput) => invoke<ProviderView>("provider_upsert", { input }),
  providerDelete: (id: string) => invoke<void>("provider_delete", { id }),
  providerTest: (id: string) => invoke<TestResult>("provider_test", { id }),
  providerFetchModels: (id: string) => invoke<ModelInfo[]>("provider_fetch_models", { id }),
  providerSetModelCaps: (providerId: string, modelId: string, caps: ModelCaps) =>
    invoke<void>("provider_set_model_caps", { providerId, modelId, caps }),
  sidecarPing: () => invoke<SidecarInfo>("sidecar_ping"),
  sidecarDownloadModels: (
    params?: { only?: "all" | "bge-m3" | "rapidocr"; force?: boolean },
    onProgress?: (ev: SidecarProgress) => void,
  ) => {
    const channel = new Channel<SidecarProgress>();
    if (onProgress) {
      channel.onmessage = onProgress;
    }
    return invoke<ModelDownloadResult>("sidecar_download_models", {
      only: params?.only ?? "all",
      force: params?.force ?? false,
      onEvent: channel,
    });
  },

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
  materialScanPaths: (paths: string[]) =>
    invoke<string[]>("material_scan_paths", { paths }),
  materialList: (params?: { courseId?: string | null; onlyImplicit?: boolean }) =>
    invoke<Material[]>("material_list", {
      courseId: params?.courseId ?? null,
      onlyImplicit: params?.onlyImplicit,
    }),
  materialGet: (id: string) => invoke<MaterialDetail>("material_get", { id }),
  materialRename: (materialId: string, title: string) =>
    invoke<Material>("material_rename", { materialId, title }),
  materialDelete: (id: string) => invoke<void>("material_delete", { id }),
  materialMoveToCourse: (materialId: string, targetCourseId: string) =>
    invoke<Material>("material_move_to_course", { materialId, targetCourseId }),
  materialReadBytes: (id: string): Promise<Uint8Array> =>
    invoke<RawBinaryBytes>("material_read_bytes", { id }).then(toBinaryUint8Array),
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

  // M2-B: Skills, Persistent Tasks, Knowledge Points, Artifacts & Citations
  skillList: () => invoke<SkillView[]>("skill_list"),
  skillGet: (slug: string) => invoke<SkillDetail>("skill_get", { slug }),
  skillToggle: (slug: string, enabled: boolean) =>
    invoke<SkillView>("skill_toggle", { slug, enabled }),
  skillSaveCustom: (input: SaveCustomSkillInput) =>
    invoke<SkillDetail>("skill_save_custom", { input }),
  skillImportMd: (
    markdown: string,
    filename?: string | null,
    options?: SkillImportMdOptions,
  ) =>
    invoke<SkillDetail>(
      "skill_import_md",
      options
        ? { markdown, filename: filename ?? null, options }
        : { markdown, filename: filename ?? null },
    ),
  skillDeleteCustom: (slug: string) =>
    invoke<void>("skill_delete_custom", { slug }),
  skillRecommendForReview: (req: ReviewSkillRecommendRequest) =>
    invoke<ReviewSkillRecommendation>("skill_recommend_for_review", { req }),
  skillEstimateCost: (req: RunSkillCommandArgs) =>
    invoke<CostEstimate>("skill_estimate_cost", { req }),
  taskStartSkill: (req: RunSkillCommandArgs, onEvent: (e: TaskEvent) => void) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("task_start_skill", { req, onEvent: channel });
  },
  taskList: (params?: { scopeKind?: string | null; scopeId?: string | null }) =>
    invoke<TaskView[]>("task_list", {
      scopeKind: params?.scopeKind ?? null,
      scopeId: params?.scopeId ?? null,
    }),
  taskGet: (taskId: string) => invoke<TaskDetailView>("task_get", { taskId }),
  taskApproveCheckpoint: (taskId: string, stepId: string, onEvent: (e: TaskEvent) => void) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("task_approve_checkpoint", { taskId, stepId, onEvent: channel });
  },
  taskResume: (taskId: string, onEvent: (e: TaskEvent) => void) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("task_resume", { taskId, onEvent: channel });
  },
  taskRetryFailed: (taskId: string, onEvent: (e: TaskEvent) => void) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("task_retry_failed", { taskId, onEvent: channel });
  },
  taskCancel: (taskId: string) => invoke<TaskView>("task_cancel", { taskId }),
  knowledgePointsList: (params?: { courseId?: string | null; materialId?: string | null }) =>
    invoke<KnowledgePointView[]>("knowledge_points_list", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
    }),
  artifactsList: (params?: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    stage?: string | null;
  }) =>
    invoke<ArtifactSummary[]>("artifacts_list", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
      planId: params?.planId ?? null,
      stage: params?.stage ?? null,
    }),
  artifactGet: (artifactId: string) => invoke<ArtifactDetail>("artifact_get", { artifactId }),
  artifactDelete: (artifactId: string) => invoke<void>("artifact_delete", { artifactId }),
  chunksResolve: (chunkIds: string[]) => invoke<ResolvedChunk[]>("chunks_resolve", { chunkIds }),

  // M2-D: Export Pipelines
  exportArtifact: (
    req: ExportArtifactRequest,
    mermaidImages?: Record<string, string>,
  ) =>
    invoke<ExportResult>(
      "export_artifact",
      mermaidImages && Object.keys(mermaidImages).length > 0
        ? { req, mermaidImages }
        : { req },
    ),
  exportCheckTools: () => invoke<ExportToolsStatus>("export_check_tools"),
  exportDownloadTools: (
    params?: { tools?: ExportToolName[]; force?: boolean },
    onProgress?: (ev: ExportToolDownloadProgress) => void,
  ) => exportDownloadTools(params, onProgress),
  exportCancelDownload: () => exportCancelDownload(),
  obsidianPushArtifacts: (req: ObsidianPushRequest) =>
    invoke<ObsidianPushResult>("obsidian_push_artifacts", { req }),
  obsidianVaultListNotes: (params?: { vaultPath?: string | null; courseId?: string | null }) =>
    invoke<ObsidianVaultNoteEntry[]>("obsidian_vault_list_notes", {
      vaultPath: params?.vaultPath ?? null,
      courseId: params?.courseId ?? null,
    }),
  obsidianVaultSyncNotes: (req: ObsidianVaultSyncRequest) =>
    invoke<ObsidianVaultSyncResult>("obsidian_vault_sync_notes", { req }),
  materialQuickClip: (input: QuickClipInput) =>
    invoke<Material>("material_quick_clip", { input }),

  // M3-A: Preview & Practice Core
  previewPrereqCheck: (params: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    sectionIds?: string[] | null;
  }) =>
    invoke<PrereqCheckReport>("preview_prereq_check", {
      courseId: params.courseId ?? null,
      materialId: params.materialId ?? null,
      planId: params.planId ?? null,
      sectionIds: params.sectionIds ?? null,
    }),
  questionsList: (params?: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    kpId?: string | null;
    difficulty?: QuestionDifficulty | null;
    kind?: QuestionKind | null;
    source?: QuestionSource | null;
  }) =>
    invoke<QuestionView[]>("questions_list", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
      planId: params?.planId ?? null,
      kpId: params?.kpId ?? null,
      difficulty: params?.difficulty ?? null,
      kind: params?.kind ?? null,
      source: params?.source ?? null,
    }),
  questionGet: (questionId: string) => invoke<QuestionView>("question_get", { questionId }),
  questionDelete: (questionId: string) => invoke<void>("question_delete", { questionId }),
  questionSubmitAttempt: (questionId: string, answerJson: string) =>
    invoke<AttemptView>("question_submit_attempt", { questionId, answerJson }),
  attemptAppeal: (attemptId: string, reason: string) =>
    invoke<AttemptView>("attempt_appeal", { attemptId, reason }),
  attemptsList: (params?: { questionId?: string | null; courseId?: string | null }) =>
    invoke<AttemptView[]>("attempts_list", {
      questionId: params?.questionId ?? null,
      courseId: params?.courseId ?? null,
    }),
  practiceImportExam: (req: PracticeImportExamRequest) =>
    invoke<ExamImportResult>("practice_import_exam", { req }),
  practiceGenerate: (req: PracticeGenerateRequest, onEvent: (e: TaskEvent) => void) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("practice_generate", { req, onEvent: channel });
  },

  // M3-B: Mistakes Notebook, Review/FSRS, Knowledge Graph, Daily Scheduler & Anki/Mindmap Export
  mistakesList: (params?: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    kpId?: string | null;
    status?: MistakeStatus | null;
    errorType?: MistakeErrorType | string | null;
  }) =>
    invoke<MistakeView[]>("mistakes_list", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
      planId: params?.planId ?? null,
      kpId: params?.kpId ?? null,
      status: params?.status ?? null,
      errorType: params?.errorType ?? null,
    }),
  mistakeCreateFromImage: ({ materialId = null, ...req }: MistakeCreateFromImageRequest) =>
    invoke<MistakeCreateFromImageResult>("mistake_create_from_image", { req, materialId }),
  mistakeUpdateStatus: (req: MistakeUpdateStatusRequest) =>
    invoke<MistakeView>("mistake_update_status", { req }),
  mistakeReadImage: (mistakeId: string) =>
    invoke<string>("mistake_read_image", { mistakeId }),
  mistakeClassify: (
    params: {
      mistakeId: string;
      outLang?: string | null;
      addonSkillIds?: string[] | null;
    },
    onEvent: (e: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    const payload: Record<string, unknown> = {
      mistakeId: params.mistakeId,
      outLang: params.outLang ?? null,
      onEvent: channel,
    };
    if (params.addonSkillIds && params.addonSkillIds.length > 0) {
      payload.addonSkillIds = params.addonSkillIds;
    }
    return invoke<TaskView>("mistake_classify", payload);
  },
  mistakeGenerateVariants: (
    params: {
      mistakeId: string;
      count?: number | null;
      difficulty?: QuestionDifficulty | null;
      outLang?: string | null;
      customPrompt?: string | null;
      addonSkillIds?: string[] | null;
    },
    onEvent: (e: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    const payload: Record<string, unknown> = {
      mistakeId: params.mistakeId,
      count: params.count ?? null,
      difficulty: params.difficulty ?? null,
      outLang: params.outLang ?? null,
      customPrompt: params.customPrompt ?? null,
      onEvent: channel,
    };
    if (params.addonSkillIds && params.addonSkillIds.length > 0) {
      payload.addonSkillIds = params.addonSkillIds;
    }
    return invoke<TaskView>("mistake_generate_variants", payload);
  },
  mistakeExport: ({ materialId = null, ...req }: MistakeExportRequest) =>
    invoke<ExportResult>("mistake_export", { req, materialId }),
  reviewDueCards: (params?: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
    limit?: number | null;
    includeUpcoming?: boolean | null;
  }) =>
    invoke<ReviewCardView[]>("review_due_cards", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
      planId: params?.planId ?? null,
      limit: params?.limit ?? null,
      includeUpcoming: params?.includeUpcoming ?? null,
    }),
  reviewSubmitRating: (cardId: string, rating: FsrsRating) =>
    invoke<ReviewSubmitResult>("review_submit_rating", { cardId, rating }),
  flashcardsList: (params?: {
    courseId?: string | null;
    materialId?: string | null;
    planId?: string | null;
  }) =>
    invoke<FlashcardView[]>("flashcards_list", {
      courseId: params?.courseId ?? null,
      materialId: params?.materialId ?? null,
      planId: params?.planId ?? null,
    }),
  knowledgeGraphGet: (
    params:
      | string
      | {
          courseId?: string | null;
          planId?: string | null;
          materialId?: string | null;
        },
  ) => {
    if (typeof params === "string") {
      return invoke<KnowledgeGraph>("knowledge_graph_get", { courseId: params });
    }
    const payload: Record<string, string> = {};
    if (params.planId) {
      payload.planId = params.planId;
    } else if (params.materialId) {
      payload.materialId = params.materialId;
    } else if (params.courseId) {
      payload.courseId = params.courseId;
    }
    return invoke<KnowledgeGraph>("knowledge_graph_get", payload);
  },
  planGenerateSchedule: (planId: string, locale?: string | null) =>
    invoke<PlanDailyTaskView[]>(
      "plan_generate_schedule",
      locale ? { planId, locale } : { planId },
    ),
  planDailyTasksList: (planId: string) =>
    invoke<PlanDailyTaskView[]>("plan_daily_tasks_list", { planId }),
  planDailyTaskUpdateStatus: (taskId: string, completed: boolean) =>
    invoke<PlanDailyTaskView>("plan_daily_task_update_status", { taskId, completed }),
  homeTodayTasks: (date?: string | null) =>
    invoke<PlanDailyTaskView[]>("home_today_tasks", { date: date ?? null }),
  homeDashboardSummary: (recentLimit?: number | null) =>
    invoke<HomeDashboardSummary>("home_dashboard_summary", {
      recentLimit: recentLimit ?? null,
    }),
  exportAnki: (req: ExportAnkiRequest) => invoke<ExportAnkiResult>("export_anki", { req }),
  exportMindmap: (req: ExportMindmapRequest, locale?: string | null) =>
    invoke<ExportMindmapResult>("export_mindmap", locale ? { req, locale } : { req }),

  // M4: Contextual AI Tutor
  tutorSessionList: (params?: { scopeType?: TutorScopeType | null; scopeId?: string | null }) =>
    invoke<TutorSession[]>("tutor_session_list", {
      scopeType: params?.scopeType ?? null,
      scopeId: params?.scopeId ?? null,
    }),
  tutorSessionCreate: (input: CreateTutorSessionInput) =>
    invoke<TutorSession>("tutor_session_create", { input }),
  tutorSessionGet: (sessionId: string) =>
    invoke<TutorSessionDetail>("tutor_session_get", { sessionId }),
  tutorSessionDelete: (sessionId: string) =>
    invoke<void>("tutor_session_delete", { sessionId }),
  tutorSend: (input: TutorSendInput) => invoke<TutorSendResult>("tutor_send", { input }),
  tutorCancel: (streamId: string) => invoke<void>("tutor_cancel", { streamId }),

  // M4-B: Interactive Templates, Sandbox Repair, Tutor Notes & Quick Flashcards
  interactiveTemplateList: () =>
    invoke<InteractiveTemplateView[]>("interactive_template_list"),
  interactiveTemplateSave: (input: SaveInteractiveTemplateInput) =>
    invoke<InteractiveTemplateDetail>("interactive_template_save", { input }),
  interactiveTemplateDelete: (id: string) =>
    invoke<void>("interactive_template_delete", { id }),
  interactiveArtifactCreate: (input: CreateInteractiveArtifactInput) =>
    invoke<ArtifactDetail>("interactive_artifact_create", { input }),
  interactiveArtifactRepair: (artifactId: string, errorReport: SandboxRuntimeError) =>
    invoke<InteractiveRepairResult>("interactive_artifact_repair", { artifactId, errorReport }),
  tutorSaveToNote: (input: TutorSaveToNoteInput) =>
    invoke<ArtifactDetail>("tutor_save_to_note", { input }),
  flashcardCreate: (input: CreateFlashcardInput) =>
    invoke<FlashcardView>("flashcard_create", { input }),

  // M5-B: .ksskill Packaging
  skillExportKsskill: (slug: string, outputPath: string) =>
    invoke<SkillPackageExportResult>("skill_export_ksskill", { slug, outputPath }),
  skillImportKsskill: (archivePath: string, overwrite?: boolean) =>
    invoke<SkillPackageImportResult>(
      "skill_import_ksskill",
      overwrite !== undefined ? { archivePath, overwrite } : { archivePath },
    ),
  skillImportFolder: (folderPath: string, overwrite?: boolean) =>
    invoke<SkillPackageImportResult>(
      "skill_import_folder",
      overwrite !== undefined ? { folderPath, overwrite } : { folderPath },
    ),
  skillImportFromUrl: (url: string, options?: SkillImportMdOptions) =>
    invoke<SkillPackageImportResult>(
      "skill_import_from_url",
      options ? { url, options } : { url },
    ),
  skillExportCustomBundle: (outputPath: string) =>
    invoke<SkillBatchBackupResult>("skill_export_custom_bundle", { outputPath }),

  // M6-B: Diagnostics & Updater
  diagnosticsExportBundle: (outputPath: string) =>
    invoke<DiagnosticsExportResult>("diagnostics_export_bundle", { outputPath }),
  appCheckUpdate: () => invoke<UpdateCheckResult>("app_check_update"),
  appInstallUpdate: (onProgress?: (ev: UpdateProgressEvent) => void) => {
    const channel = new Channel<UpdateProgressEvent>();
    if (onProgress) {
      channel.onmessage = onProgress;
    }
    return invoke<UpdateCheckResult>("app_install_update", { onEvent: channel });
  },
  appRestart: () => invoke<void>("app_restart"),

  // R1-R5: Research Hub
  researchProjectList: () => invoke<ResearchProjectView[]>("research_project_list"),
  researchProjectUpsert: (input: ResearchProjectInput) =>
    invoke<ResearchProjectView>("research_project_upsert", { input }),
  researchProjectDelete: (id: string) => invoke<void>("research_project_delete", { id }),
  researchProjectAddPaper: (
    projectId: string,
    paperId: string,
    role?: ProjectPaperRole | string | null,
  ) =>
    invoke<void>("research_project_add_paper", {
      projectId,
      paperId,
      role: role ?? null,
    }),
  researchProjectRemovePaper: (projectId: string, paperId: string) =>
    invoke<void>("research_project_remove_paper", { projectId, paperId }),
  researchPaperList: (filter?: PaperListFilter | null) =>
    invoke<PaperListResponse>("research_paper_list", { filter: filter ?? null }),
  researchPaperGet: (id: string) => invoke<PaperView>("research_paper_get", { id }),
  researchPaperGetByMaterial: (materialId: string) =>
    invoke<PaperView | null>("research_paper_get_by_material", { materialId }),
  researchPaperCreate: (input: PaperCreateInput) =>
    invoke<PaperView>("research_paper_create", { input }),
  researchPaperUpdate: (input: PaperUpdateInput) =>
    invoke<PaperView>("research_paper_update", { input }),
  researchPaperDelete: (id: string) => invoke<void>("research_paper_delete", { id }),
  researchPaperSearch: (input: PaperSearchInput) =>
    invoke<PaperSearchResponse>("research_paper_search", { input }),
  researchPaperIngestPdf: (
    params: { paperId: string; pdfUrl?: string | null; enableVision?: boolean | null },
    onEvent?: (e: PaperIngestEvent) => void,
  ) => {
    const channel = new Channel<PaperIngestEvent>();
    if (onEvent) {
      channel.onmessage = onEvent;
    }
    return invoke<PaperView>("research_paper_ingest_pdf", {
      paperId: params.paperId,
      pdfUrl: params.pdfUrl ?? null,
      enableVision: params.enableVision ?? null,
      onEvent: channel,
    });
  },
  researchPaperImportLocalPdf: (
    params: {
      path: string;
      projectId?: string | null;
      paperId?: string | null;
      enableVision?: boolean | null;
    },
    onEvent?: (e: PaperIngestEvent) => void,
  ) => {
    const channel = new Channel<PaperIngestEvent>();
    if (onEvent) {
      channel.onmessage = onEvent;
    }
    return invoke<PaperView>("research_paper_import_local_pdf", {
      path: params.path,
      projectId: params.projectId ?? null,
      paperId: params.paperId ?? null,
      enableVision: params.enableVision ?? null,
      onEvent: channel,
    });
  },
  researchPaperImportByIdentifier: (
    params: { identifier: string; projectId?: string | null; downloadPdf?: boolean | null },
    onEvent?: (e: PaperIngestEvent) => void,
  ) => {
    const channel = new Channel<PaperIngestEvent>();
    if (onEvent) {
      channel.onmessage = onEvent;
    }
    return invoke<PaperView>("research_paper_import_by_identifier", {
      identifier: params.identifier,
      projectId: params.projectId ?? null,
      downloadPdf: params.downloadPdf ?? null,
      onEvent: channel,
    });
  },
  researchPaperImportBib: (input: BibImportInput) =>
    invoke<BatchPaperImportResult>("research_paper_import_bib", { input }),
  researchZoteroInspect: (zoteroDir?: string | null) =>
    invoke<ZoteroInspectResult>("research_zotero_inspect", { zoteroDir: zoteroDir ?? null }),
  researchZoteroScanImport: (input: ZoteroScanInput) =>
    invoke<BatchPaperImportResult>("research_zotero_scan_import", { input }),
  researchZoteroPushPapers: (input: ZoteroPushInput) =>
    invoke<ZoteroPushResult>("research_zotero_push_papers", { input }),
  researchCitationsExport: (input: CitationExportInput) =>
    invoke<CitationExportResult>("research_citations_export", { input }),
  researchNoteList: (paperId: string, noteKind?: PaperNoteKind | string | null) =>
    invoke<PaperNoteView[]>("research_note_list", {
      paperId,
      noteKind: noteKind ?? null,
    }),
  researchNoteUpsert: (input: PaperNoteUpsertInput) =>
    invoke<PaperNoteView>("research_note_upsert", { input }),
  researchNoteDelete: (id: string) => invoke<void>("research_note_delete", { id }),
  researchNoteExportMd: (paperId: string, outputPath: string) =>
    invoke<ExportResult>("research_note_export_md", { paperId, outputPath }),
  researchCitationGraphGet: (params?: { paperId?: string | null; projectId?: string | null }) =>
    invoke<CitationGraphViewData>("research_citation_graph_get", {
      paperId: params?.paperId ?? null,
      projectId: params?.projectId ?? null,
    }),
  researchCitationGraphFetch: (input: CitationGraphFetchInput) =>
    invoke<CitationGraphViewData>("research_citation_graph_fetch", { input }),
  researchArtifactsList: (params?: { projectId?: string | null; paperId?: string | null }) =>
    invoke<ArtifactSummary[]>("research_artifacts_list", {
      projectId: params?.projectId ?? null,
      paperId: params?.paperId ?? null,
    }),
  researchCompareMatrixExportCsv: (artifactId: string, outputPath: string) =>
    invoke<ExportResult>("research_compare_matrix_export_csv", { artifactId, outputPath }),
  researchS2KeyStatus: () => invoke<S2ApiKeyStatus>("research_s2_key_status"),
  researchS2KeySet: (apiKey?: string | null) =>
    invoke<S2ApiKeyStatus>("research_s2_key_set", { apiKey: apiKey ?? null }),
};

export function getSandboxArtifactUrl(artifactId: string, theme?: "light" | "dark"): string {
  const encodedId = encodeURIComponent(artifactId);
  const query = theme ? `?theme=${encodeURIComponent(theme)}` : "";
  return buildKsProtocolUrl("ks-sandbox", `/artifact/${encodedId}${query}`);
}

export async function listenLlmEvents(handlers: {
  onDelta?: (payload: LlmDeltaPayload) => void;
  onDone?: (payload: LlmDonePayload) => void;
  onError?: (payload: LlmErrorPayload) => void;
}): Promise<() => void> {
  if (typeof window === "undefined") {
    return () => {};
  }
  const unlisteners: UnlistenFn[] = [];
  let disposed = false;

  try {
    const fns = await Promise.all([
      listen<LlmDeltaPayload>("llm:delta", (ev) => {
        if (ev.payload) handlers.onDelta?.(ev.payload);
      }),
      listen<LlmDonePayload>("llm:done", (ev) => {
        if (ev.payload) handlers.onDone?.(ev.payload);
      }),
      listen<LlmErrorPayload>("llm:error", (ev) => {
        if (ev.payload) handlers.onError?.(ev.payload);
      }),
    ]);
    if (disposed) {
      for (const fn of fns) {
        try {
          void Promise.resolve(fn()).catch(() => {});
        } catch {
          // ignore
        }
      }
      return () => {};
    }
    unlisteners.push(...fns);
  } catch {
    // Event internals unavailable in non-Tauri test environments
  }

  return () => {
    disposed = true;
    for (const fn of unlisteners) {
      try {
        void Promise.resolve(fn()).catch(() => {});
      } catch {
        // ignore
      }
    }
  };
}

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
  contextWindow?: string | null;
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

export type TaskStatus =
  | "queued"
  | "running"
  | "paused"
  | "awaiting_approval"
  | "completed"
  | "failed"
  | "cancelled";

export type TaskStepStatus =
  | "pending"
  | "running"
  | "completed"
  | "failed"
  | "skipped"
  | "paused";

export type SkillStage = LearningStage | "research" | "any";
export type SkillScope =
  | "section"
  | "material"
  | "course"
  | "plan"
  | "mistake"
  | "paper"
  | "research_project";
export type SkillSource = "builtin" | "research" | "community" | "custom" | "skill_md";

export interface SkillAttribution {
  repo: string;
  repoUrl: string;
  url: string;
  stars: number;
  starsVerifiedAt: string;
  license: string;
  author: string;
  commitSha: string;
  category: string;
  path: string;
  adaptedNote: string | null;
}

export interface SkillView {
  id: string;
  version: string;
  source: SkillSource | string;
  stage: string;
  scope: string[];
  name: Record<string, string>;
  description: Record<string, string>;
  params: Record<string, unknown>;
  enabled: boolean;
  outputType: string;
  attribution?: SkillAttribution | null;
}

export type SkillSummary = SkillView;

export interface SkillStepDef {
  id: string;
  use:
    | "retrieve"
    | "llm"
    | "map"
    | "reduce"
    | "parallel"
    | "validate"
    | "render"
    | "vision"
    | "checkpoint"
    | "agent_loop";
  role?: ModelRole | string | null;
  prompt?: string | null;
  when?: string | null;
  with?: Record<string, unknown>;
  output?: { format: string; schema?: string | null } | null;
  over?: string | null;
  steps?: SkillStepDef[];
}

export interface SkillOutputDef {
  type: string;
  from: string;
}

export interface ReviewSkillRecommendRequest {
  scopeKind: "course" | "plan" | "material" | "section";
  scopeId: string;
  outLang?: string | null;
  goalHint?: string | null;
}

export interface RecommendedSkillItem {
  skillId: string;
  name: string;
  source: string;
  enabled: boolean;
  autoSelected: boolean;
  reason: string;
  score: number;
}

export interface ReviewScopeStats {
  materialCount: number;
  totalPages: number;
  sectionCount: number;
  kinds: string[];
  hasFormulas: boolean;
  weakKpCount: number;
  openMistakeCount: number;
}

export interface ReviewSkillRecommendation {
  primarySkillId: string;
  primaryReason: string;
  recommendedDetail: string;
  primaryCandidates: RecommendedSkillItem[];
  addonCandidates: RecommendedSkillItem[];
  scopeStats: ReviewScopeStats;
}

export interface SkillDetail extends SkillView {
  definitionYaml: string;
  steps: SkillStepDef[];
  output: SkillOutputDef;
  promptTemplates: Record<string, string>;
  skillMd: string;
  createdAt: number;
  updatedAt: number;
}

export interface SaveCustomSkillInput {
  slug?: string | null;
  id?: string | null;
  version?: string | null;
  stage?: SkillStage | string | null;
  scope?: SkillScope[] | string[] | null;
  name?: Record<string, string> | null;
  description?: Record<string, string> | null;
  detailEnabled?: boolean | null;
  outputType?: string | null;
  definitionYaml?: string | null;
  promptTemplates: Record<string, string>;
  enabled?: boolean | null;
  skillMd?: string | null;
}

export interface RunSkillRequest {
  skillId: string;
  scopeKind: string;
  scopeId: string;
  sectionIds?: string[] | null;
  detail?: string | null;
  outLang?: string | null;
  customPrompt?: string | null;
  title?: string | null;
  addonSkillIds?: string[] | null;
  paperIds?: string[] | null;
  paperId?: string | null;
  citationStyle?: CitationExportFormat | null;
}

export type RunSkillCommandArgs = RunSkillRequest;

export interface CostEstimate {
  promptTokens: number;
  completionTokens: number;
  estimatedCostCny: number;
  currency: string;
  stepCount: number;
  roleUsed: string;
  modelUsed: string;
  isDeepseekPricing: boolean;
}

export interface TaskView {
  id: string;
  kind: string;
  skillId: string | null;
  scopeKind: string;
  scopeId: string;
  title: string;
  status: TaskStatus;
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

export interface TaskStepView {
  id: string;
  taskId: string;
  stepKey: string;
  ord: number;
  title: string;
  stepKind: string;
  status: TaskStepStatus;
  checkpointPayloadJson?: string | null;
  checkpointDecisionJson?: string | null;
  promptTokens: number;
  completionTokens: number;
  attempts: number;
  errorCode: string | null;
  errorMessage: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface TaskDetailView {
  task: TaskView;
  steps: TaskStepView[];
}

export interface KnowledgePointView {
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

export interface ArtifactSummary {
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

export interface ResolvedChunk {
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

export interface ArtifactDetail {
  summary: ArtifactSummary;
  contentMd: string;
  sectionIds: string[];
  citations: Record<string, ResolvedChunk>;
  metadataJson: string;
}

export type TaskEvent =
  | { type: "started"; task: TaskView }
  | {
      type: "step_started";
      taskId: string;
      stepId: string;
      stepKey: string;
      title: string;
      completedSteps: number;
      totalSteps: number;
    }
  | {
      type: "step_completed";
      taskId: string;
      stepId: string;
      stepKey: string;
      completedSteps: number;
      totalSteps: number;
    }
  | {
      type: "step_failed";
      taskId: string;
      stepId: string;
      stepKey: string;
      code: string;
      message: string;
    }
  | { type: "completed"; task: TaskView; artifactId: string | null }
  | { type: "failed"; task: TaskView; code: string; message: string }
  | { type: "cancelled"; task: TaskView };

export type ExportFormat =
  | "markdown"
  | "markdown_zip"
  | "docx"
  | "pdf"
  | "html"
  | "latex_zip";

export type AcademicVenue = "generic" | "neurips" | "iclr" | "acl" | "ieee";

export interface ExportArtifactRequest {
  format: ExportFormat;
  artifactIds: string[];
  outputPath: string;
  includeCitations: boolean;
  title?: string | null;
  venue?: AcademicVenue | null;
  projectId?: string | null;
}

export interface ExportResult {
  outputPath: string;
  format: ExportFormat;
  bytesWritten: number;
  artifactCount: number;
  missingCitations: number;
  warnings: string[];
}

export interface ExportToolsStatus {
  pandocAvailable: boolean;
  pandocPath: string | null;
  pandocVersion: string | null;
  typstAvailable: boolean;
  typstPath: string | null;
  typstVersion: string | null;
  fontsAvailable: boolean;
  cjkFonts: string[];
}

export interface ObsidianPushRequest {
  artifactIds: string[];
  vaultPath?: string | null;
  subfolder?: string | null;
  assetsDir?: string | null;
  includeCitations?: boolean | null;
  useWikilinkEmbeds?: boolean | null;
  tags?: string[] | null;
  projectId?: string | null;
}

export interface ObsidianPushResult {
  vaultPath: string;
  notePaths: string[];
  updatedExistingCount: number;
  createdCount: number;
  copiedAssetsCount: number;
  bytesWritten: number;
  warnings: string[];
}

export interface ObsidianNoteMetadata {
  frontmatterTags: string[];
  aliases: string[];
  wikilinks: string[];
}

export interface ObsidianVaultNoteEntry {
  relativePath: string;
  title: string;
  sizeBytes: number;
  modifiedAt: number;
  syncedMaterialId: string | null;
  needsUpdate: boolean;
}

export interface ObsidianVaultSyncRequest {
  vaultPath?: string | null;
  relativePaths: string[];
  courseId?: string | null;
  enableVision?: boolean | null;
}

export interface ObsidianVaultSyncItem {
  material: Material;
  sourceRelPath: string;
  action: string;
  metadata: ObsidianNoteMetadata;
}

export interface ObsidianVaultSyncResult {
  createdCount: number;
  updatedCount: number;
  unchangedCount: number;
  items: ObsidianVaultSyncItem[];
  warnings: string[];
}

export interface QuickClipInput {
  title?: string | null;
  markdown?: string | null;
  url?: string | null;
  courseId?: string | null;
}

export type QuestionKind =
  | "mcq"
  | "tf"
  | "single_choice"
  | "multi_choice"
  | "fill_blank"
  | "short_answer"
  | "calculation"
  | "proof";

export type QuestionDifficulty = "basic" | "intermediate" | "challenge";

export type QuestionSource = "diagnostic" | "ai" | "exam_import" | "variant" | "manual";

export type PrereqStatus = "mastered" | "needs_review" | "untested";

export interface PrereqItem {
  kpId: string;
  kpTitle: string;
  requiredByKpIds: string[];
  requiredByTitles: string[];
  status: PrereqStatus;
  pastAttempts: number;
  pastAccuracy: number | null;
  chunkIds: string[];
}

export interface PrereqCheckReport {
  courseId: string;
  overallStatus: "ready" | "needs_review" | "untested" | "no_kp_data";
  targetKpCount: number;
  masteredCount: number;
  needsReviewCount: number;
  untestedCount: number;
  items: PrereqItem[];
}

export interface QuestionView {
  id: string;
  courseId: string;
  materialId: string | null;
  sectionId: string | null;
  kpId: string | null;
  kpIds: string[];
  source: QuestionSource;
  kind: QuestionKind;
  difficulty: QuestionDifficulty;
  stem: string;
  options: string[];
  answerKey: string;
  rubric: string | null;
  explanation: string | null;
  tags: string[];
  sourceTaskId: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface RubricCriterionItem {
  criterion: string;
  maxPoints: number;
  awardedPoints?: number | null;
  comment?: string | null;
}

export interface AttemptView {
  id: string;
  questionId: string;
  answerJson: string;
  isCorrect: boolean;
  score: number;
  maxScore: number;
  feedback: string;
  gradingMode: "objective" | "rubric";
  rubricBreakdown: RubricCriterionItem[];
  mistakeId: string | null;
  originalScore: number | null;
  originalFeedback: string | null;
  appealed: boolean;
  appealReason: string | null;
  appealedScore: number | null;
  appealedFeedback: string | null;
  appealedAt: number | null;
  createdAt: number;
  updatedAt: number;
}

export type SubjectProfileId =
  | "auto"
  | "stem_math"
  | "stem_engineering"
  | "humanities"
  | "social_science"
  | "medicine_bio";

export interface SubjectWeightMatrixInput {
  questionTypeWeights?: Record<string, number>;
  focusDimensionWeights?: Record<string, number>;
}

export interface PracticeGenerateRequest {
  scopeKind: string;
  scopeId: string;
  sectionIds?: string[] | null;
  difficulty?: QuestionDifficulty | null;
  count?: number | null;
  questionTypes?: QuestionKind[] | null;
  kpIds?: string[] | null;
  subjectProfile?: SubjectProfileId | null;
  weightMatrix?: SubjectWeightMatrixInput | null;
  outLang?: string | null;
  customPrompt?: string | null;
  title?: string | null;
  addonSkillIds?: string[] | null;
}

export interface PracticeImportExamRequest {
  filePath?: string | null;
  materialId?: string | null;
  courseId?: string | null;
  planId?: string | null;
  outLang?: string | null;
}

export interface ExamImportResult {
  material: Material;
  task: TaskView;
  importedCount: number;
  questions: QuestionView[];
}

export type MistakeStatus = "open" | "reviewed" | "resolved";
export type MistakeErrorType =
  | "concept_unclear"
  | "misread_question"
  | "calculation_error"
  | "method_unknown"
  | "knowledge_gap";

export interface MistakeView {
  id: string;
  courseId: string;
  questionId: string | null;
  attemptId: string | null;
  kpId: string | null;
  kpIds?: string[];
  kpTitle?: string | null;
  status: MistakeStatus;
  errorType: MistakeErrorType | string;
  errorReason: string | null;
  diagnosis: string | null;
  flawedRule?: string | null;
  invariantRule?: string | null;
  verifiedByAttemptId?: string | null;
  sourceImagePath: string | null;
  stem: string;
  notes: string | null;
  answerKey?: string | null;
  explanation?: string | null;
  variantQuestionIds: string[];
  variantCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface MistakeCreateFromImageRequest {
  courseId: string;
  materialId?: string | null;
  imagePath: string;
  kpId?: string | null;
  notes?: string | null;
}

export interface MistakeCreateFromImageResult {
  mistake: MistakeView;
  ocrText: string;
  visionUsed: boolean;
  warnings: string[];
}

export interface MistakeUpdateStatusRequest {
  mistakeId: string;
  status?: MistakeStatus | null;
  notes?: string | null;
  errorType?: MistakeErrorType | string | null;
  errorReason?: string | null;
  diagnosis?: string | null;
  kpId?: string | null;
}

export interface MistakeExportRequest {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  status?: MistakeStatus | null;
  errorType?: MistakeErrorType | null;
  mistakeIds?: string[] | null;
  format: ExportFormat;
  outputPath: string;
  includeCitations?: boolean;
  title?: string | null;
}

export type MasteryTier = "weak" | "learning" | "mastered";

export interface KnowledgeGraphNode {
  id: string;
  title: string;
  summary: string;
  difficulty: number;
  importance: number;
  masteryScore: number;
  tier: MasteryTier;
  attemptCount: number;
  accuracy: number | null;
  openMistakeCount: number;
  dueCardCount: number;
  chunkIds: string[];
}

export interface KnowledgeGraphEdge {
  fromId: string;
  toId: string;
  strength: number;
}

export interface KnowledgeGraph {
  courseId: string;
  nodes: KnowledgeGraphNode[];
  edges: KnowledgeGraphEdge[];
}

export type ReviewCardState = "new" | "learning" | "review" | "relearning";
export type FsrsRating = 1 | 2 | 3 | 4;

export interface ReviewCardView {
  id: string;
  courseId: string;
  flashcardId: string | null;
  kpId: string | null;
  kpTitle?: string | null;
  front: string;
  back: string;
  tags: string[];
  state: ReviewCardState;
  reps: number;
  lapses: number;
  stability: number;
  difficulty: number;
  dueAt: number;
  lastReviewAt: number | null;
  nextIntervalsDays?: Partial<Record<FsrsRating, number>> | null;
  createdAt: number;
  updatedAt: number;
}

export interface ReviewSubmitResult {
  card: ReviewCardView;
  logId: string;
  rating: FsrsRating;
  elapsedDays: number;
  scheduledDays: number;
  nextDueAt: number;
  stateBefore: string;
  stateAfter: string;
}

export interface FlashcardView {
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

export type LearningStage = "preview" | "learn" | "practice" | "mistakes" | "review";

export interface PlanDailyTaskView {
  id: string;
  planId: string;
  planTitle?: string | null;
  courseId: string | null;
  kpId: string | null;
  kpTitle?: string | null;
  stage: LearningStage;
  title: string;
  scheduledDate: string;
  ord: number;
  completed: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface HomeRecentPaper {
  id: string;
  materialId: string | null;
  title: string;
  year: number | null;
  venue: string | null;
  readStatus: PaperReadStatus | string;
  updatedAt: number;
}

export interface HomeDashboardSummary {
  coursesCount: number;
  materialsCount: number;
  plansCount: number;
  artifactsCount: number;
  papersCount: number;
  researchProjectsCount: number;
  activeTasksCount: number;
  dueReviewCardsCount: number;
  recentMaterials: Material[];
  recentArtifacts: ArtifactSummary[];
  recentPapers: HomeRecentPaper[];
}

export type AnkiExportFormat = "apkg" | "csv";

export interface ExportAnkiRequest {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  kpId?: string | null;
  cardIds?: string[] | null;
  format: AnkiExportFormat;
  outputPath: string;
  title?: string | null;
  deckName?: string | null;
}

export interface ExportAnkiResult {
  outputPath: string;
  format: AnkiExportFormat;
  cardCount: number;
  bytesWritten: number;
}

export type MindmapExportFormat = "markmap_html" | "xmind" | "opml";

export interface ExportMindmapRequest {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  format: MindmapExportFormat;
  outputPath: string;
  title?: string | null;
}

export interface ExportMindmapResult {
  outputPath: string;
  format: MindmapExportFormat;
  nodeCount: number;
  bytesWritten: number;
}

export type TutorScopeType =
  | "global"
  | "course"
  | "plan"
  | "material"
  | "kp"
  | "mistake"
  | "artifact"
  | "paper"
  | "research_project";

export interface TutorSession {
  id: string;
  title: string;
  scopeType: TutorScopeType;
  scopeId: string | null;
  paperProjectId?: string | null;
  materialId: string | null;
  kpId: string | null;
  mistakeId: string | null;
  artifactId: string | null;
  providerId: string | null;
  modelId: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface TutorMessage {
  id: string;
  sessionId: string;
  role: "system" | "user" | "assistant";
  content: string;
  citations: ResolvedChunk[];
  citationsJson: string | null;
  contextSnippet: string | null;
  tokenIn: number;
  tokenOut: number;
  createdAt: string;
  autoSelectedSkillIds?: string[];
}

export interface CreateTutorSessionInput {
  title?: string | null;
  scopeType?: TutorScopeType | null;
  scopeId?: string | null;
  paperProjectId?: string | null;
  materialId?: string | null;
  kpId?: string | null;
  mistakeId?: string | null;
  artifactId?: string | null;
  providerId?: string | null;
  modelId?: string | null;
}

export interface TutorSessionDetail {
  session: TutorSession;
  messages: TutorMessage[];
}

export interface TutorSendInput {
  sessionId: string;
  content: string;
  targetPage?: number;
  contextSnippet?: string | null;
  outLang?: string | null;
  role?: ModelRole | null;
  providerId?: string | null;
  modelId?: string | null;
  materialId?: string | null;
  kpId?: string | null;
  mistakeId?: string | null;
  artifactId?: string | null;
  topK?: number | null;
  addonSkillIds?: string[] | null;
  smartSkillMode?: boolean | null;
}

export interface TutorSendResult {
  streamId: string;
  userMessageId: string;
  assistantMessageId: string;
}

export interface LlmDeltaPayload {
  streamId: string;
  sessionId: string;
  messageId: string;
  delta: string;
  reasoningDelta: string | null;
}

export interface LlmDonePayload {
  streamId: string;
  sessionId: string;
  messageId: string;
  content: string;
  citations: ResolvedChunk[];
  usage: Usage | null;
  cancelled: boolean;
  autoSelectedSkillIds?: string[];
}

export interface LlmErrorPayload {
  streamId: string;
  sessionId: string;
  messageId: string;
  code: string;
  message: string;
}

// M4-B: Interactive HTML Templates, Sandbox Repair, Tutor Notes & Quick Flashcards

export interface InteractiveTemplateView {
  id: string;
  slug: string;
  name: Record<string, string>;
  description: Record<string, string>;
  category: string;
  source: string;
  createdAt: number;
  updatedAt: number;
}

export interface InteractiveTemplateDetail extends InteractiveTemplateView {
  htmlTemplate: string;
  jsonSchema: string;
}

export interface SaveInteractiveTemplateInput {
  id?: string | null;
  slug?: string | null;
  name: Record<string, string>;
  description?: Record<string, string> | null;
  category: string;
  htmlTemplate: string;
  jsonSchema?: string | null;
}

export interface CreateInteractiveArtifactInput {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  kpId?: string | null;
  templateSlug?: string | null;
  title: string;
  ksDataJson?: string | null;
  rawHtml?: string | null;
  prompt?: string | null;
  outLang?: string | null;
}

export interface SandboxRuntimeError {
  artifactId: string;
  message: string;
  line?: number | null;
  col?: number | null;
  stack?: string | null;
}

export interface InteractiveRepairResult {
  artifact: ArtifactDetail;
  repairRound: number;
  maxRounds: number;
  repairedSummary: string;
}

export interface TutorSaveToNoteInput {
  sessionId: string;
  messageIds?: string[] | null;
  title?: string | null;
}

export interface CreateFlashcardInput {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  kpId?: string | null;
  front: string;
  back: string;
  tags?: string[] | null;
}

// M5-B: .ksskill Package DTOs

export interface SkillImportMdOptions {
  stageOverride?: string | null;
  scopeOverride?: string[] | null;
  overwrite?: boolean | null;
}

export interface SkillPackageExportResult {
  outputPath: string;
  slug: string;
  bytesWritten: number;
  fileCount: number;
}

export interface SkillBatchBackupResult {
  outputPath: string;
  exportedCount: number;
  bytesWritten: number;
}

export interface SkillPackageImportResult {
  skill: SkillDetail;
  warnings: string[];
  skippedScripts: string[];
}

// M6-B: Diagnostics & Updater DTOs

export interface DiagnosticsExportResult {
  outputPath: string;
  bytesWritten: number;
  logFileCount: number;
  crashLogCount: number;
}

export interface UpdateCheckResult {
  status:
    | "unconfigured"
    | "up_to_date"
    | "available"
    | "installed"
    | "installer_launched"
    | "error"
    | string;
  currentVersion: string;
  latestVersion: string | null;
  notes: string | null;
  message: string | null;
  releaseUrl?: string | null;
  assetName?: string | null;
  assetSize?: number | null;
  installerPath?: string | null;
  updateMode?: "tauri_updater" | "github_release" | string | null;
}

export interface UpdateProgressEvent {
  stage: "checking" | "downloading" | "verifying" | "launching" | "installed" | string;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
}

// R1-R5: Research Hub DTOs

export type ResearchProjectStatus = "active" | "archived" | "completed";
export type PaperReadStatus = "unread" | "skimming" | "reading" | "finished" | "revisit";
export type ProjectPaperRole = "core" | "baseline" | "survey" | "related";
export type PaperNoteKind = "insight" | "method" | "question" | "critique" | "equation" | "todo";
export type AcademicProviderId =
  | "arxiv"
  | "dblp"
  | "openalex"
  | "semantic_scholar"
  | "crossref"
  | "pubmed"
  | "biorxiv";
export type CitationExportFormat = "bibtex" | "ris" | "apa" | "gbt7714";
export type CitationEdgeKind = "cites" | "cited_by";
export type CitationGraphNodeStatus = "finished" | "in_library_pdf" | "metadata_only" | "recommended";

export interface ResearchProjectView {
  id: string;
  title: string;
  description: string | null;
  field: string | null;
  tags: string[];
  status: ResearchProjectStatus;
  paperCount: number;
  finishedCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface ResearchProjectInput {
  id?: string | null;
  title: string;
  description?: string | null;
  field?: string | null;
  tags?: string[] | null;
  status?: ResearchProjectStatus | null;
}

export interface PaperSearchResult {
  externalId: string;
  sourceProvider: AcademicProviderId;
  sources: AcademicProviderId[];
  title: string;
  authors: string[];
  abstractText: string | null;
  year: number | null;
  venue: string | null;
  doi: string | null;
  arxivId: string | null;
  openalexId: string | null;
  s2Id: string | null;
  url: string | null;
  pdfUrl: string | null;
  isOpenAccess: boolean;
  citationCount: number;
  referenceCount: number;
  bibtexRaw: string | null;
  inLibraryPaperId: string | null;
}

export interface PaperSearchInput {
  query: string;
  providers?: AcademicProviderId[] | null;
  yearFrom?: number | null;
  yearTo?: number | null;
  openAccessOnly?: boolean | null;
  sortBy?: "relevance" | "citations" | "year" | null;
  limit?: number | null;
}

export interface ProviderSearchStatus {
  provider: AcademicProviderId;
  ok: boolean;
  resultCount: number;
  errorCode: string | null;
  message: string | null;
}

export interface PaperSearchResponse {
  results: PaperSearchResult[];
  providerStatuses: ProviderSearchStatus[];
}

export interface PaperView {
  id: string;
  materialId: string | null;
  materialParseStatus: ParseStatus | null;
  title: string;
  authors: string[];
  abstractText: string | null;
  year: number | null;
  venue: string | null;
  doi: string | null;
  arxivId: string | null;
  openalexId: string | null;
  s2Id: string | null;
  url: string | null;
  pdfUrl: string | null;
  isOpenAccess: boolean;
  citationCount: number;
  referenceCount: number;
  bibtexRaw: string | null;
  readStatus: PaperReadStatus;
  rating: number;
  tags: string[];
  tldrJson: string | null;
  reproChecklistJson: string | null;
  sourceProvider: string | null;
  projectIds: string[];
  projectRoles?: Record<string, ProjectPaperRole>;
  noteCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface PaperListFilter {
  projectId?: string | null;
  readStatus?: PaperReadStatus | null;
  tag?: string | null;
  search?: string | null;
  hasPdf?: boolean | null;
  limit?: number | null;
  offset?: number | null;
}

export interface PaperListResponse {
  items: PaperView[];
  total: number;
}

export interface PaperCreateInput {
  projectId?: string | null;
  role?: ProjectPaperRole | null;
  title: string;
  authors?: string[] | null;
  abstractText?: string | null;
  year?: number | null;
  venue?: string | null;
  doi?: string | null;
  arxivId?: string | null;
  openalexId?: string | null;
  s2Id?: string | null;
  url?: string | null;
  pdfUrl?: string | null;
  isOpenAccess?: boolean | null;
  citationCount?: number | null;
  referenceCount?: number | null;
  bibtexRaw?: string | null;
  tags?: string[] | null;
  sourceProvider?: string | null;
}

export interface PaperUpdateInput {
  id: string;
  title?: string | null;
  authors?: string[] | null;
  abstractText?: string | null;
  year?: number | null;
  venue?: string | null;
  readStatus?: PaperReadStatus | null;
  rating?: number | null;
  tags?: string[] | null;
  tldrJson?: string | null;
  reproChecklistJson?: string | null;
}

export type PaperIngestEvent =
  | { type: "downloading"; bytesReceived: number; totalBytes: number | null }
  | { type: "importing"; stage: string; done: number; total: number }
  | { type: "ready"; paper: PaperView }
  | { type: "error"; code: string; message: string };

export interface PaperNoteView {
  id: string;
  paperId: string;
  pageNumber: number;
  quoteText: string | null;
  contentMd: string;
  noteKind: PaperNoteKind;
  createdAt: number;
  updatedAt: number;
}

export interface PaperNoteUpsertInput {
  id?: string | null;
  paperId: string;
  pageNumber?: number | null;
  quoteText?: string | null;
  contentMd: string;
  noteKind?: PaperNoteKind | null;
}

export interface CitationExportInput {
  paperIds: string[];
  format: CitationExportFormat;
  outputPath?: string | null;
  includeNotes?: boolean | null;
}

export interface CitationExportResult {
  format: CitationExportFormat;
  content: string;
  count: number;
}

export interface BibImportInput {
  content: string;
  formatHint?: "auto" | "bibtex" | "ris" | null;
  projectId?: string | null;
  importAttachedPdfs?: boolean | null;
  baseDir?: string | null;
}

export interface ZoteroScanInput {
  zoteroDir: string;
  projectId?: string | null;
  importPdfs?: boolean | null;
  collectionName?: string | null;
  collectionId?: number | null;
  importNotes?: boolean | null;
}

export interface ZoteroCollectionNode {
  id: number;
  key: string;
  name: string;
  parentId: number | null;
  fullPath: string;
  itemCount: number;
}

export interface ZoteroInspectResult {
  detectedDir: string | null;
  activeDir: string | null;
  valid: boolean;
  collections: ZoteroCollectionNode[];
}

export interface ZoteroPushInput {
  paperIds: string[];
  includeNotes?: boolean | null;
}

export interface ZoteroPushResult {
  pushedCount: number;
  connectorReachable: boolean;
  fallbackRis: string;
}

export interface BatchPaperImportResult {
  importedCount: number;
  deduplicatedCount: number;
  pdfImportedCount: number;
  skippedCount: number;
  papers: PaperView[];
  warnings: string[];
}

export interface CitationGraphNode {
  nodeId: string;
  paperId: string | null;
  externalId: string;
  title: string;
  authors: string[];
  year: number | null;
  doi: string | null;
  arxivId: string | null;
  url: string | null;
  pdfUrl: string | null;
  abstractText: string | null;
  citationCount: number;
  status: CitationGraphNodeStatus;
  hop: number;
}

export interface CitationGraphEdge {
  id: string;
  sourceNodeId: string;
  targetNodeId: string;
  edgeKind: CitationEdgeKind;
}

export interface CitationGraphViewData {
  nodes: CitationGraphNode[];
  edges: CitationGraphEdge[];
  cachedAt: number | null;
}

export interface CitationGraphFetchInput {
  paperId?: string | null;
  projectId?: string | null;
  forceRefresh?: boolean | null;
}

export interface S2ApiKeyStatus {
  hasKey: boolean;
}

export interface PaperTldrCard {
  researchQuestion: string;
  coreHypothesis: string;
  methodology: string;
  datasetsAndBaselines: string[];
  keyFindings: string[];
  novelty: string[];
  limitations: string[];
  codeAndDataLinks: string[];
  generatedAt: number;
}

export interface ReproChecklistItem {
  id: string;
  category: string;
  item: string;
  status: "present" | "missing" | "partial" | string;
  checked: boolean;
  evidenceCitation?: string | null;
}
