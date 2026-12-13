/**
 * Typed Tauri IPC wrappers for KnowStar v2 Specialized Agents (9 full-lifecycle agents)
 * and Scoped Cross-Session Agent Memory (`global` | `course` | `research_project`).
 * Keep in sync with `src-tauri/src/tutor/agent_commands.rs`, `agent_session.rs`, and `memory.rs`.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { TutorMessage, TutorSession } from "@/lib/ipc";

export const AGENT_STREAM_EVENT_NAME = "ks:agent-stream";

export type AgentLoopLiveEvent =
  | { kind: "turn_started"; turn: number }
  | { kind: "reasoning_delta"; turn: number; delta: string }
  | { kind: "text_delta"; turn: number; delta: string }
  | {
      kind: "tool_started";
      turn: number;
      callId: string;
      toolName: string;
      argsPreview: string;
    }
  | {
      kind: "tool_finished";
      turn: number;
      callId: string;
      toolName: string;
      isError: boolean;
      denied: boolean;
      outputPreview: string;
    };

export interface AgentStreamPayload {
  sessionId?: string | null;
  taskId?: string | null;
  stepId?: string | null;
  agentId: string;
  event: AgentLoopLiveEvent;
}

export interface LiveToolCallItem {
  turn: number;
  callId: string;
  toolName: string;
  argsPreview: string;
  status: "running" | "done" | "error" | "denied";
  outputPreview?: string;
}

export interface LiveAgentStreamState {
  agentId: string;
  turn: number;
  reasoning: string;
  text: string;
  tools: LiveToolCallItem[];
  updatedAt: number;
}

const MAX_LIVE_REASONING_CHARS = 24_000;
const MAX_LIVE_TOOLS = 64;

export function reduceAgentStreamState(
  prev: LiveAgentStreamState | null,
  payload: AgentStreamPayload,
): LiveAgentStreamState {
  const base: LiveAgentStreamState = prev ?? {
    agentId: payload.agentId,
    turn: 1,
    reasoning: "",
    text: "",
    tools: [],
    updatedAt: Date.now(),
  };
  const ev = payload.event;
  const now = Date.now();

  switch (ev.kind) {
    case "turn_started": {
      const nextTurn = ev.turn;
      const isNewTurn = prev !== null && nextTurn > base.turn;
      const nextReasoning =
        isNewTurn && base.reasoning.trim().length > 0 && !base.reasoning.endsWith("\n\n")
          ? `${base.reasoning}\n\n`
          : base.reasoning;
      return {
        ...base,
        agentId: payload.agentId || base.agentId,
        turn: nextTurn,
        reasoning: nextReasoning,
        text: isNewTurn ? "" : base.text,
        updatedAt: now,
      };
    }
    case "reasoning_delta": {
      const combined = base.reasoning + ev.delta;
      const bounded =
        combined.length > MAX_LIVE_REASONING_CHARS
          ? combined.slice(combined.length - MAX_LIVE_REASONING_CHARS)
          : combined;
      return {
        ...base,
        agentId: payload.agentId || base.agentId,
        turn: ev.turn || base.turn,
        reasoning: bounded,
        updatedAt: now,
      };
    }
    case "text_delta":
      return {
        ...base,
        agentId: payload.agentId || base.agentId,
        turn: ev.turn || base.turn,
        text: base.text + ev.delta,
        updatedAt: now,
      };
    case "tool_started": {
      const idx = base.tools.findIndex((item) => item.callId === ev.callId);
      const nextItem: LiveToolCallItem = {
        turn: ev.turn,
        callId: ev.callId,
        toolName: ev.toolName,
        argsPreview: ev.argsPreview,
        status: "running",
      };
      const tools =
        idx >= 0
          ? base.tools.map((item, i) => (i === idx ? { ...item, ...nextItem } : item))
          : [...base.tools.slice(-(MAX_LIVE_TOOLS - 1)), nextItem];
      return {
        ...base,
        agentId: payload.agentId || base.agentId,
        turn: ev.turn || base.turn,
        tools,
        updatedAt: now,
      };
    }
    case "tool_finished": {
      const status: LiveToolCallItem["status"] = ev.denied
        ? "denied"
        : ev.isError
          ? "error"
          : "done";
      const idx = base.tools.findIndex((item) => item.callId === ev.callId);
      const tools =
        idx >= 0
          ? base.tools.map((item, i) =>
              i === idx
                ? {
                    ...item,
                    status,
                    outputPreview: ev.outputPreview,
                  }
                : item,
            )
          : [
              ...base.tools.slice(-(MAX_LIVE_TOOLS - 1)),
              {
                turn: ev.turn,
                callId: ev.callId,
                toolName: ev.toolName,
                argsPreview: "",
                status,
                outputPreview: ev.outputPreview,
              },
            ];
      return {
        ...base,
        agentId: payload.agentId || base.agentId,
        turn: ev.turn || base.turn,
        tools,
        updatedAt: now,
      };
    }
  }
}

type AgentStreamHandler = (payload: AgentStreamPayload) => void;
const inProcessAgentStreamHandlers = new Set<AgentStreamHandler>();

/** Dispatches an `AgentStreamPayload` directly to active subscribers (used in unit tests). */
export function dispatchAgentStreamEvent(payload: AgentStreamPayload): void {
  for (const handler of inProcessAgentStreamHandlers) {
    handler(payload);
  }
}

/**
 * Subscribes to live `ks:agent-stream` events emitted by Rust specialized agents.
 * Safely no-ops Tauri's IPC listener when running in jsdom without Tauri event internals,
 * while still honoring in-process test dispatches via `dispatchAgentStreamEvent`.
 */
export function subscribeAgentStream(handler: AgentStreamHandler): () => void {
  inProcessAgentStreamHandlers.add(handler);

  let unlisten: (() => void) | null = null;
  let disposed = false;

  if (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in window &&
    "__TAURI_EVENT_PLUGIN_INTERNALS__" in window
  ) {
    listen<AgentStreamPayload>(AGENT_STREAM_EVENT_NAME, (event) => {
      if (event.payload) {
        handler(event.payload);
      }
    })
      .then((fn) => {
        if (disposed) {
          void Promise.resolve(fn()).catch(() => {});
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {
        // Ignore if event plugin unavailable in mocked environments
      });
  }

  return () => {
    disposed = true;
    inProcessAgentStreamHandlers.delete(handler);
    if (unlisten) {
      try {
        void Promise.resolve(unlisten()).catch(() => {});
      } catch {
        // Ignore unregister errors in mocked Tauri environments
      }
    }
  };
}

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
