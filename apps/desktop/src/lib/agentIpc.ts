/**
 * Typed Tauri IPC wrappers for KnowStar v2 Specialized Learning Agents
 * (`socratic-coach`, `feynman-examiner`, & `misconception-diagnostician`).
 * Keep in sync with `src-tauri/src/tutor/agent_commands.rs` & `agent_session.rs`.
 */
import { invoke } from "@tauri-apps/api/core";
import type { TutorMessage, TutorSession } from "@/lib/ipc";

export type AgentDomain = "learning" | "research";
export type AgentMode = "interactive" | "background";
export type LearningAgentId =
  | "socratic-coach"
  | "feynman-examiner"
  | "misconception-diagnostician";

export interface AgentLocalizedText {
  "zh-CN": string;
  "en-US": string;
}

export interface AgentManifestSummary {
  id: string;
  version: string;
  domain: AgentDomain;
  mode: AgentMode;
  name: AgentLocalizedText;
  description: AgentLocalizedText;
  allowedTools: string[];
}

export interface AgentToolEvent {
  toolName: string;
  summary: string;
  isError: boolean;
}

export interface AgentSessionSnapshot {
  session: TutorSession;
  agentId: string;
  agentName: string;
  messages: TutorMessage[];
  phase: string;
  phaseTitle: string;
  hintLevel: number;
  maxHintLevel: number;
  turnCount: number;
  completed: boolean;
  revealUnlocked: boolean;
  canUnlockReveal: boolean;
  toolEvents: AgentToolEvent[];
  summary: string | null;
  mistakeId?: string | null;
  flawedRule?: string | null;
  invariantRule?: string | null;
  mistakeErrorType?: string | null;
  mistakeResolved?: boolean;
  verifiedByAttemptId?: string | null;
  defenseMode?: boolean;
}

export interface AgentSessionStartInput {
  agentId: LearningAgentId | string;
  sessionId?: string | null;
  scopeKind?: string | null;
  scopeId?: string | null;
  questionId?: string | null;
  kpId?: string | null;
  mistakeId?: string | null;
  selectedText?: string | null;
  learnerDraft?: string | null;
  defenseMode?: boolean;
  transferContext?: string | null;
  outLang?: string | null;
  providerId?: string | null;
  modelId?: string | null;
  resumeExisting?: boolean;
  generateOpening?: boolean;
}

export interface AgentSessionSendInput {
  sessionId: string;
  content: string;
  requestReveal?: boolean;
  finishAudit?: boolean;
  outLang?: string | null;
}

export const agentApi = {
  listManifests: () => invoke<AgentManifestSummary[]>("agent_list_manifests"),

  sessionStart: (input: AgentSessionStartInput) =>
    invoke<AgentSessionSnapshot>("agent_session_start", { input }),

  sessionGet: (sessionId: string) =>
    invoke<AgentSessionSnapshot>("agent_session_get", { sessionId }),

  sessionSend: (input: AgentSessionSendInput) =>
    invoke<AgentSessionSnapshot>("agent_session_send", { input }),
};
