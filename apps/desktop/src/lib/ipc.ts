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
};
