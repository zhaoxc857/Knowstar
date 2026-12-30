import { useQuery, type QueryClient } from "@tanstack/react-query";
import { workspaceAgent, type AgentRun } from "@/lib/workspaceAgentIpc";
import {
  invalidateAfterFlashcardCreate, invalidateAfterPlanMutation, invalidateAfterQuestionBankMutation,
  invalidateQueryKeys,
} from "@/lib/learningCacheSync";
import { refreshAgentNote } from "../quickNotes/noteSession";

export function useAgentSessions(enabled: boolean) {
  return useQuery({
    queryKey: ["workspaceAgentSessions"], queryFn: () => workspaceAgent.sessions(),
    enabled, retry: false, staleTime: 30_000,
  }).data ?? [];
}

function active(run: AgentRun) {
  return run.phase === "queued" || run.phase === "running";
}

function newest(previous: AgentRun | undefined, incoming: AgentRun) {
  return previous && previous.seq > incoming.seq ? previous : incoming;
}

function mergeRuns(previous: AgentRun[] = [], incoming: AgentRun[]) {
  const byId = new Map(previous.map(r => [r.taskId, r]));
  for (const item of incoming) byId.set(item.taskId, newest(byId.get(item.taskId), item));
  return [...byId.values()].sort((a, b) => a.createdAt - b.createdAt);
}

export function useAgentRuns(sessionId: string | null, taskId?: string | null) {
  const list = useQuery({
    queryKey: ["workspaceAgentRuns", sessionId], queryFn: () => workspaceAgent.list(sessionId!),
    enabled: !!sessionId, retry: false,
    refetchInterval: query => query.state.data?.some(active) ? 1500 : false,
    structuralSharing: (old, items) => mergeRuns(old as AgentRun[] | undefined, items as AgentRun[]),
  });
  // A task outlives its chat. A deep link must work even after chat deletion.
  const detail = useQuery({
    queryKey: ["workspaceAgentRun", taskId], queryFn: () => workspaceAgent.get(taskId!),
    enabled: !!taskId, retry: false,
    refetchInterval: query => query.state.data && active(query.state.data) ? 1500 : false,
    structuralSharing: (old, item) => newest(old as AgentRun | undefined, item as AgentRun),
  });
  const selected = detail.data && (!sessionId || detail.data.sessionId === sessionId) ? detail.data : null;
  return {
    runs: mergeRuns(list.data, selected ? [selected] : []),
    error: detail.error ?? (selected ? null : list.error),
  };
}

export function syncAgentRun(qc: QueryClient, run: AgentRun) {
  qc.setQueryData<AgentRun>(["workspaceAgentRun", run.taskId], prior => newest(prior, run));
  qc.setQueryData<AgentRun[]>(["workspaceAgentRuns", run.sessionId], prior => mergeRuns(prior, [run]));
  void invalidateQueryKeys(qc, [["tasks"], ["task", run.taskId], ["workspaceAgentSessions"], ["usageSummary"]]);
  if (!(run.phase === "applied" && run.receiptId || run.phase === "undone" && run.undoReceiptId)) return;
  void qc.invalidateQueries({ queryKey: ["workspaceAgentContext"] });
  switch (run.intent?.kind) {
    case "plan":
      void invalidateAfterPlanMutation(qc);
      break;
    case "note":
    case "addNote":
      if (run.scope.materialId) void refreshAgentNote(run.scope.materialId);
      void qc.invalidateQueries({ queryKey: ["quick-notes"] });
      break;
    case "practice":
      void invalidateAfterQuestionBankMutation(qc);
      break;
    case "flashcard":
      void invalidateAfterFlashcardCreate(qc);
  }
}
