import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { api, isAppError, type TaskView, type AppSettings } from "@/lib/ipc";
import type { ReviewDraft, ReviewStart } from "@/lib/reviewIpc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

// An ambiguous response can outlive the modal. Only the exact receipt can
// be replayed, and never in another workspace or scope.
type Receipt = { request: ReviewStart; status: "starting" | "uncertain" };
type Receipts = Map<string, Receipt>;
const pending = new WeakMap<QueryClient, StoreApi<Receipts>>();
function receiptStore(qc: QueryClient) {
  let store = pending.get(qc);
  if (!store) {
    store = createStore<Receipts>(() => new Map());
    pending.set(qc, store);
  }
  return store;
}
export function configuration(qc: QueryClient) {
  const settings = qc.getQueryData<AppSettings>(["settings"]);
  return JSON.stringify([settings?.roles, settings?.roleFallbacks, qc.getQueryData(["providers"])]);
}

// Use the same provider identity as the quote. Never infer subscription
// billing from a model name, a missing price or the currently selected role.
export function usePlanTarget() {
  const { data } = useQuery({ queryKey: ["providers"], queryFn: api.providersList, enabled: false });
  const ids = new Set(data?.filter(provider => provider.kind === "chatgpt").map(provider => provider.id));
  return (target: { providerId: string }) => ids.has(target.providerId);
}
async function withTimeout<T>(work: Promise<T>) {
  let timer = 0;
  try {
    return await Promise.race([
      work,
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => reject({ code: "timeout", message: "" }), 30000);
      }),
    ]);
  } finally {
    window.clearTimeout(timer);
  }
}
export function useReviewModels() {
  const qc = useQueryClient();
  // Observe existing app configuration without loading providers or credentials.
  // Keep both entries alive while editing and synchronously invalidate on writes.
  useQuery({ queryKey: ["settings"], queryFn: api.settingsGet, enabled: false });
  useQuery({ queryKey: ["providers"], queryFn: api.providersList, enabled: false });
  const subscribe = useCallback(
    (change: () => void) =>
      qc.getQueryCache().subscribe((event) => {
        const name = event.query.queryKey[0];
        if (
          (name === "settings" || name === "providers") &&
          (event.type === "updated" || event.type === "removed")
        )
          change();
      }),
    [qc],
  );
  return useSyncExternalStore(subscribe, () => configuration(qc));
}
export function useReviewQuote(
  draft: ReviewDraft | null,
  session: string,
  onStarted: (task: TaskView) => void,
) {
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const [generation] = useState(() => workspace.getState().generation);
  const [instance] = useState(() => crypto.randomUUID());
  const [revision, setRevision] = useState(0);
  const sequence = useRef(0);
  // The instance that submitted may unmount before the server replies.
  // Remounted editors observe the same lock and its eventual release.
  const receipts = receiptStore(qc);
  const receipt = useStore(receipts, (entries) => entries.get(session));
  const starting = receipt?.status === "starting";
  const uncertain = receipt?.status === "uncertain";
  function updateReceipt(next?: Receipt) {
    const entries = new Map(receipts.getState());
    if (next) entries.set(session, next);
    else entries.delete(session);
    receipts.setState(entries, true);
  }
  const [startError, setStartError] = useState<unknown>();
  const active = useRef<string | null>(null);
  const models = useReviewModels();
  const draftKey = JSON.stringify([draft, models, revision]);
  const key = ["reviewEstimate", instance, draftKey];
  useLayoutEffect(() => {
    active.current = draftKey;
    return () => {
      active.current = null;
    };
  }, [draftKey]);
  function invalidate() {
    active.current = null;
    setRevision(++sequence.current);
    setStartError(null);
  }
  const estimate = useQuery({
    queryKey: key,
    enabled: !!draft && !uncertain && !starting,
    queryFn: async ({ signal }) => {
      await new Promise((resolve) => window.setTimeout(resolve, 200));
      signal.throwIfAborted();
      return withTimeout(api.reviewEstimate(draft!));
    },
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
  });
  const data =
    draft && !estimate.error && !estimate.isFetching && !uncertain ? estimate.data : undefined;
  const canStart = !!data && !starting;
  const currentWorkspace = () =>
    !workspace.getState().restoring && workspace.getState().generation === generation;
  async function start(replay = false) {
    if (
      starting ||
      receipt !== receipts.getState().get(session) ||
      active.current !== draftKey ||
      sequence.current !== revision ||
      !currentWorkspace()
    )
      return;
    let request = receipt?.request;
    if (replay) {
      if (!uncertain || !request) return;
    } else {
      const current = qc.getQueryState(key);
      if (
        !canStart ||
        !data ||
        request ||
        models !== configuration(qc) ||
        current?.isInvalidated ||
        current?.fetchStatus !== "idle" ||
        current.data !== data
      )
        return;
      request = { quoteId: data.quoteId, digest: data.digest, requestId: crypto.randomUUID() };
    }
    updateReceipt({ request, status: "starting" });
    setStartError(null);
    let task: TaskView;
    try {
      task = await withTimeout(
        api.reviewStart(request, (event) => {
          if (currentWorkspace()) applyTaskEventToCache(qc, event);
        }),
      );
    } catch (err) {
      // Only a definitive rejection releases the idempotency key. A timeout,
      // transport failure or malformed response may already have created a task.
      const definite =
        isAppError(err) &&
        [
          "review_quote_stale",
          "review_quote_expired",
          "review_source_stale",
          "review_scope_invalid",
          "review_request_conflict",
          "review_history_denied",
          "invalid_input",
          "role_not_configured",
        ].includes(err.code);
      updateReceipt(definite ? undefined : { request, status: "uncertain" });
      if (!currentWorkspace()) return;
      if (definite && err.code === "review_source_stale")
        void qc.invalidateQueries({ queryKey: ["reviewSourceList"] });
      if (active.current === null) return;
      if (definite) invalidate();
      setStartError(err);
      return;
    }
    updateReceipt();
    if (!currentWorkspace()) return;
    void qc.invalidateQueries({ queryKey: ["tasks"] });
    void qc.invalidateQueries({ queryKey: ["artifacts"] });
    if (active.current === null) return;
    invalidate();
    useTaskDrawerStore.getState().openDrawer(task.id);
    onStarted(task);
  }
  return {
    canStart,
    start,
    invalidate,
    starting,
    uncertain,
    startError,
    data,
    error: estimate.error,
    isLoading: estimate.isFetching,
  };
}
