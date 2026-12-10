/**
 * Typed Tauri IPC wrappers for KnowStar v2 Specialized Agents (9 full-lifecycle agents)
 * and Scoped Cross-Session Agent Memory (`global` | `course` | `research_project`).
 * Keep in sync with `src-tauri/src/tutor/agent_commands.rs`, `agent_session.rs`, and `memory.rs`.
 */
import { invoke } from "@tauri-apps/api/core";
import type { TutorMessage, TutorSession } from "@/lib/ipc";

export type AgentDomain = "learning" | "research";
export type AgentMode = "interactive" | "background";
export type EpistemicMode = "exploration" | "grounded";

export type LearningAgentId =
  | "socratic-coach"
  | "feynman-examiner"
  | "misconception-diagnostician";

export type ResearchAgentId =
  | "literature-scout"
  | "research-design-advisor"
  | "dataset-architect"
  | "experiment-analyst"
  | "manuscript-drafter"
  | "claim-citation-auditor";

export type SpecializedAgentId = LearningAgentId | ResearchAgentId;

export type AgentMemoryScope = "global" | "course" | "research_project";

export type AgentMemoryCategory =
  | "hypothesis"
  | "dataset_spec"
  | "weakness_profile"
  | "finding"
  | "preference"
  | "constraint";

export interface AgentMemoryRecord {
  id: string;
  scopeKind: AgentMemoryScope;
  scopeId: string;
  category: AgentMemoryCategory;
  memoryKey: string;
  content: string;
  sourceAgentId: string | null;
  confidence: number;
  pinned: boolean;
  accessCount: number;
  createdAt: number;
  updatedAt: number;
}

export interface AgentMemoryListFilter {
  scopeKind?: AgentMemoryScope | null;
  scopeId?: string | null;
  category?: AgentMemoryCategory | null;
  query?: string | null;
  includeGlobal?: boolean;
  pinnedOnly?: boolean;
  limit?: number | null;
}

export interface AgentMemoryUpsertInput {
  id?: string | null;
  scopeKind: AgentMemoryScope;
  scopeId?: string | null;
  category: AgentMemoryCategory;
  memoryKey: string;
  content: string;
  sourceAgentId?: string | null;
  confidence?: number | null;
  pinned?: boolean | null;
}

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
  epistemicMode?: EpistemicMode | null;
}

export interface AgentSessionStartInput {
  agentId: SpecializedAgentId | string;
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
  epistemicMode?: EpistemicMode | null;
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
  epistemicMode?: EpistemicMode | null;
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

  agentMemoriesList: (filter?: AgentMemoryListFilter | null) =>
    invoke<AgentMemoryRecord[]>("agent_memories_list", {
      filter: filter ?? null,
    }),

  agentMemoryUpsert: (input: AgentMemoryUpsertInput) =>
    invoke<AgentMemoryRecord>("agent_memory_upsert", { input }),

  agentMemoryDelete: (id: string) =>
    invoke<boolean>("agent_memory_delete", { id }),

  agentMemoriesClear: (
    scopeKind: AgentMemoryScope,
    scopeId?: string | null,
    keepPinned: boolean = true,
  ) =>
    invoke<number>("agent_memories_clear", {
      scopeKind,
      scopeId: scopeId ?? null,
      keepPinned,
    }),
};
