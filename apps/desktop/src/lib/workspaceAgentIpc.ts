import { invokeCommand as invoke } from "./invoke";
import type { ModelRole, TaskStatus, TaskView } from "./ipc";

export type AgentKind = "plan" | "note" | "addNote" | "practice" | "flashcard" | "read";
export interface PlanMove { index: number; day: string; minutes: number; startMinute?: number }
export interface NoteBlock { id: string; before: string; after: string }
export type AgentIntent =
  | { kind: "plan"; title: string; startDay: string; minutes: number[]; moves?: PlanMove[]; focusKpIds?: string[] }
  | { kind: "note"; expectedRevision: number; blocks: NoteBlock[] }
  | { kind: "addNote"; text: string }
  | { kind: "practice" | "flashcard"; front: string; back: string; mistakeId?: string }
  | { kind: "read" };
export interface AgentSelector {
  materialRevision?: string | null; courseIds: string[]; materialId?: string | null; page?: number | null; planId?: string | null;
  selection?: { text: string; rect?: { x:number; y:number; width:number; height:number } } | null;
}
export interface AgentStart extends AgentSelector {
  sessionId: string; clientRequestId: string; userText: string;
  intent?: AgentIntent | null; // Omit for text input. Only an explicit model role allows generation.
  modelRole?: ModelRole | null; maxTokens?: number; maxCostCny?: number | null; expectedTarget?: string;
  directAdd?: boolean; noteDirty?: boolean;
}
export interface AgentAction {
  taskId: string; action: "revise" | "apply" | "reject" | "cancel" | "pause" | "resume" | "retry" | "undoPreview" | "undo";
  revision?: number; digest?: string; intent?: AgentIntent; userText?: string; noteDirty?: boolean;
}
export interface AgentChange {
  id: string; type: string; before: string | null; after: string; day?: string; minutes?: number; startMinute?: number;
}
export interface AgentContext {
  calendar?: {id: string; title: string}[];
  chapters?: {id: string; title: string}[];
  courses: { id: string; title: string; evidence: number; plans: number; tasks: number; weakKps?: {id:string;title:string;score:number}[] }[];
  materials: {id: string; title: string}[];
  mistakes: {id: string; title: string}[];
  note: {revision: number; blocks: {id: string; before: string}[]; sourceStatus?: string} | null;
  materialRevision: string | null;
}
export type AgentModelMode = "mock" | "local" | "subscription" | "provider";
export interface AgentEstimate {
  target: string; model: string; mode: AgentModelMode; maxTokens: number; estimatedCostCny: number | null;
}
export interface AgentRun {
  taskId: string; sessionId: string; attemptId: string; seq: number; userText: string; message: string;
  status: TaskStatus; phase: "queued" | "running" | "paused" | "awaiting_approval" | "rejected" | "cancelled" | "stale" | "failed" | "applied" | "undo_preview" | "undone" | "completed";
  scope: Omit<AgentSelector, "selection"> & {materialRevision:string|null; selection?: {textHash:string} | null};
  risk: "L0" | "L1" | "L2"; intent: AgentIntent | null;
  revision: number; digest: string; expiresAt: number | null;
  changes: AgentChange[]; conflicts: string[]; omitted: string[];
  days: { day: string; occupied: number; budget: number; minutes: number }[];
  receiptId: string | null; undoReceiptId: string | null; refs: {type: string; id: string}[];
  model: string | null; tokens: number | null; maxTokens: number; costCny: number | null;
  mode?: AgentModelMode | null;
  estimatedInputTokens?: number | null; estimatedCostCny?: number | null; maxCostCny?: number | null;
  promptTokens?: number | null; completionTokens?: number | null; attemptNumber?: number | null;
  usageSource?: "unknown" | "estimated" | "reported" | null;
  createdAt: number; updatedAt: number; errorCode: string | null;
}

export interface AgentSettings {
  morning: boolean; evening: boolean; exam: boolean; due: boolean;
  morningHour: number; eveningHour: number; quietStart: number; quietEnd: number;
  maxDaily: number; dailyTokens: number;
}
export interface AgentReminder {
  day: string; kind: "morning" | "evening" | "exam" | "due"; count: number;
}

function valid(value: unknown): asserts value {
  if (!value) throw new Error("Invalid workspace agent response");
}
function record(x: unknown): x is Record<string, unknown> {
  return typeof x === "object" && x !== null && !Array.isArray(x);
}
function strings(x: unknown): x is string[] {
  return Array.isArray(x) && x.every(item => typeof item === "string");
}
function records(x: unknown, keys: string[]) {
  return Array.isArray(x) && x.every(row => record(row) && keys.every(k => typeof row[k] === "string"));
}

function validIntent(x: unknown) {
  if (!record(x)) return false;
  switch (x.kind) {
    case "plan":
      return typeof x.title === "string" && typeof x.startDay === "string" &&
        Array.isArray(x.minutes) && x.minutes.length > 0 && x.minutes.every(Number.isSafeInteger) &&
        (x.focusKpIds == null || strings(x.focusKpIds)) &&
        (x.moves == null || (Array.isArray(x.moves) && x.moves.every(move =>
          record(move) && Number.isSafeInteger(move.index) && typeof move.day === "string" &&
          Number.isSafeInteger(move.minutes) && (move.startMinute == null || Number.isSafeInteger(move.startMinute)))));
    case "note":
      return Number.isSafeInteger(x.expectedRevision) && records(x.blocks, ["id","before","after"]);
    case "addNote":
      return typeof x.text === "string";
    case "practice":
    case "flashcard":
      return typeof x.front === "string" && typeof x.back === "string";
    case "read": return true;
    default: return false;
  }
}

function mode(value: unknown) {
  return typeof value === "string" && ["mock","local","subscription","provider"].includes(value);
}
const money = (n: unknown) => n === null || (typeof n === "number" && Number.isFinite(n) && n >= 0);

export function decodeAgentRun(x: unknown): AgentRun {
  valid(record(x) && typeof x.taskId === "string" && typeof x.sessionId === "string" &&
    typeof x.attemptId === "string" && Number.isSafeInteger(x.seq) && typeof x.userText === "string" &&
    typeof x.message === "string" && typeof x.digest === "string" && Number.isSafeInteger(x.revision) &&
    typeof x.status === "string" && ["queued","running","paused","awaiting_approval","cancelled","completed","failed"].includes(x.status) &&
    typeof x.phase === "string" && ["queued","running","paused","awaiting_approval","rejected","cancelled","stale","failed","applied","undo_preview","undone","completed"].includes(x.phase) &&
    record(x.scope) && strings(x.scope.courseIds) && typeof x.risk === "string" && ["L0","L1","L2"].includes(x.risk) &&
    records(x.changes, ["id","type","after"]) && strings(x.omitted) && strings(x.conflicts) &&
    records(x.refs, ["type","id"]) && records(x.days, ["day"]) &&
    (x.mode == null || mode(x.mode)) &&
    (x.usageSource == null || (typeof x.usageSource === "string" && ["unknown","estimated","reported"].includes(x.usageSource))) &&
    [x.tokens,x.promptTokens,x.completionTokens,x.estimatedInputTokens,x.attemptNumber].every(n =>
      n == null || (typeof n === "number" && Number.isSafeInteger(n) && n >= 0)) &&
    [x.costCny,x.estimatedCostCny,x.maxCostCny].every(n => n === undefined || money(n)) &&
    (x.intent === null || validIntent(x.intent)) &&
    (!["applied","undo_preview","undone"].includes(x.phase) || (typeof x.receiptId === "string" && x.receiptId.length > 0)) &&
    (x.phase !== "undone" || (typeof x.undoReceiptId === "string" && x.undoReceiptId.length > 0)));
  return x as unknown as AgentRun;
}

export const workspaceAgent = {
  async estimate(modelRole: ModelRole, maxTokens: number): Promise<AgentEstimate> {
    const data = await invoke("workspace_agent_estimate", { modelRole, maxTokens });
    valid(record(data) && typeof data.target === "string" && /^[a-f0-9]{64}$/.test(data.target) &&
      typeof data.model === "string" && data.model.trim() && mode(data.mode) &&
      data.maxTokens === maxTokens && money(data.estimatedCostCny));
    return data as unknown as AgentEstimate;
  },
  guides(sessionId: string) {
    return invoke<TaskView[]>("workspace_agent_guides", {sessionId});
  },
  bindGuide(sessionId: string, taskId: string) {
    return invoke<void>("workspace_agent_bind_guide", {sessionId, taskId});
  },
  pauseGuide(sessionId: string, taskId: string) {
    return invoke<TaskView>("workspace_agent_pause_guide", {sessionId, taskId});
  },
  async sessions(): Promise<string[]> {
    const data = await invoke("workspace_agent_sessions");
    valid(strings(data));
    return data;
  },
  async context(input: AgentSelector): Promise<AgentContext> {
    const data = await invoke("workspace_agent_context", { input });
    valid(record(data) && records(data.courses, ["id","title"]) && records(data.materials, ["id","title"]) &&
      records(data.calendar, ["id","title"]) && records(data.chapters, ["id","title"]) &&
      records(data.mistakes, ["id","title"]) && (data.note === null ||
      (record(data.note) && Number.isSafeInteger(data.note.revision) && records(data.note.blocks, ["id","before"]))));
    return data as unknown as AgentContext;
  },
  async start(input: AgentStart) {
    return decodeAgentRun(await invoke("workspace_agent_start", { input }));
  },
  async get(taskId: string) {
    return decodeAgentRun(await invoke("workspace_agent_get", { taskId }));
  },
  async list(sessionId: string) {
    const data = await invoke("workspace_agent_list", { sessionId });
    valid(Array.isArray(data));
    return data.map(decodeAgentRun);
  },
  async action(input: AgentAction) {
    return decodeAgentRun(await invoke("workspace_agent_action", { input }));
  },
  preferences(input?: AgentSettings) {
    return invoke<AgentSettings>("workspace_agent_preferences", { input });
  },
  reminders() {
    return invoke<AgentReminder[]>("workspace_agent_reminders");
  },
};
