import type { QueryClient } from "@tanstack/react-query";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { AgentIntent, AgentKind, AgentRun, NoteBlock } from "@/lib/workspaceAgentIpc";
import type { TutorContext } from "@/stores/tutorDrawerStore";

export type PlanInput = Extract<AgentIntent, { kind: "plan" }>;
export type NoteInput = Extract<AgentIntent, { kind: "note" }>;
export interface Draft {
  creatingSessionId?: string;
  request?: {signature: string; id: string};
  busy?: boolean;
  edits?: Record<string, ProposalEdit>;
  text: string;
  courseIds: string[];
  materialId: string;
  editing: AgentKind | null;
  plan?: PlanInput;
  note?: NoteInput;
  front: string;
  back: string;
  mistakeId: string;
  reader?: TutorContext;
}

interface ProposalEdit {
  digest: string;
  plan?: PlanInput;
  instruction: string;
  blocks: NoteBlock[];
  checked: string[];
}

export function proposalEdit(draft: StoreApi<Draft>, run: AgentRun) {
  const blocks = run.intent?.kind === "note" ? run.intent.blocks : [];
  const edit = draft.getState().edits?.[run.taskId];
  const value: ProposalEdit = edit?.digest === run.digest ? edit : {
    digest: run.digest, blocks, checked: blocks.map(b => b.id), instruction: "",
  };
  function update(change: Partial<ProposalEdit>) {
    draft.setState(({ edits }) => ({ edits: { ...edits, [run.taskId]: { ...value, ...change } } }));
  }
  return { value, update };
}

const empty: Draft = {
  text: "", courseIds: [], materialId: "", editing: null, front: "", back: "", mistakeId: "",
};

// Just like tutor drafts, never persist unsent selections, notes or model consent.
export function agentDraft(client: QueryClient, key: string) {
  const generation = materialImportQueue(client).workspace.getState().generation;
  const current = sessions.get(client);
  const drafts = current?.generation === generation ? current.drafts : new Map<string, StoreApi<Draft>>();
  const existing = drafts.get(key);
  if (existing) return existing;
  const store = createStore<Draft>(() => empty);
  drafts.set(key, store);
  sessions.set(client, { drafts, generation });
  return store;
}

const sessions = new WeakMap<QueryClient, { drafts: Map<string, StoreApi<Draft>>; generation: number }>();

export function draftKey(sessionId: string | null, context: TutorContext) {
  return sessionId ?? "new:" + context.scopeType + ":" + (context.scopeId ?? "");
}

export function dropAgentDraft(client: QueryClient, sessionId: string) {
  sessions.get(client)?.drafts.delete(sessionId);
}
