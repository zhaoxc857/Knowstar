import type { QueryClient } from "@tanstack/react-query";
import { createStore } from "zustand/vanilla";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import { invalidateAfterMaterialOrCourseMutation, invalidateQueryKeys } from "@/lib/learningCacheSync";

type Failure = { path: string; error: unknown };

interface ImportObserver {
  owner?: { current: boolean };
  onStart?: (path: string, batchId: number) => void;
  onEvent?: (event: ImportEvent) => void;
  onImported?: (material: Material) => void;
  onFailure?: (error: unknown) => void;
  onComplete?: (materials: Material[]) => void;
}

interface ImportInput {
  courseId: string | null;
  enableVision: boolean;
  paths: string[];
}

async function notify(callback: () => void | Promise<void>) {
  try {
    await callback();
  } catch (error) {
    // A view failure must not mark a successful IPC as failed or stop the worker.
    console.error("Material import observer failed", error);
  }
}

export interface ImportBatch {
  id: number;
  courseId: string | null;
  enableVision: boolean;
  state: "queued" | "running" | "completed";
  current: number;
  total: number;
  fileName: string;
  progress: Extract<ImportEvent, { type: "progress" }> | null;
  failures: Failure[];
  ready: Material[];
  bundling: boolean;
}

export function importFileName(path: string) {
  return path.split(/[/\\]/).pop() || path;
}

// Own the worker at application (QueryClient) lifetime. Route components are
// optional observers. Never consult the currently displayed course mid-batch.
function createImportQueue(qc: QueryClient) {
  const batches = createStore<ImportBatch[]>(() => []);
  const workspace = createStore(() => ({ restoring: false, generation: 0 }));
  const pending: Array<ImportInput & { id: number }> = [];
  const observers = new Map<number, ImportObserver>();
  let preparing = 0;
  let working = false;
  let nextId = 1;

  function update(id: number, change: Partial<ImportBatch>) {
    batches.setState((all) => all.map((b) => b.id === id ? { ...b, ...change } : b), true);
  }

  // Cover file dialogs, scans and course creation before a batch has an id.
  async function prepare(action: () => Promise<void>) {
    if (workspace.getState().restoring) return;
    preparing++;
    try {
      await action();
    } finally {
      preparing--;
    }
  }

  function beginRestore() {
    if (preparing || working || pending.length || batches.getState().some((b) => b.bundling) || workspace.getState().restoring) return null;
    workspace.setState({ restoring: true });
    return (applied: boolean) => {
      if (applied) {
        observers.clear();
        batches.setState([], true);
      }
      workspace.setState(({ generation }) => ({
        restoring: false, generation: applied ? generation + 1 : generation,
      }));
    };
  }

  function detach(owner: object) {
    for (const [id, observer] of observers) {
      if (observer.owner === owner) observers.delete(id);
    }
  }

  // Successful imports are history, but their shortcuts must follow changes
  // to the library. Keep the original failures available for a later retry.
  function forgetMaterial(materialId: string) {
    batches.setState((all) => all.map((batch) => {
      const ready = batch.ready.filter((m) => m.id !== materialId);
      return ready.length === batch.ready.length ? batch : { ...batch, ready };
    }), true);
  }

  async function run(batch: ImportInput & { id: number }) {
    const { id, paths, courseId, enableVision } = batch;
    const currentReady = () => batches.getState().find((b) => b.id === id)?.ready ?? [];
    const failures: Failure[] = [];
    // A refetch must not turn a successful import into a failed file or
    // strand the following batches. Refresh the live lists in the background
    // and invalidate expensive downstream views once, at the batch boundary.
    const refreshError = (error: unknown) => console.error("Material list refresh failed", error);
    let refreshing: Promise<void> | undefined;
    let nextRefresh = 0;
    for (const [index, path] of paths.entries()) {
      update(id, { state: "running", current: index + 1, fileName: importFileName(path), progress: null });
      void notify(() => observers.get(id)?.onStart?.(path, id));
      let listening = true;
      try {
        const material = await api.materialImport({ path, courseId, enableVision }, (event) => {
          if (!listening) return;
          if (event.type === "progress") update(id, { progress: event });
          void notify(() => observers.get(id)?.onEvent?.(event));
        });
        if (material.parseStatus === "ready") {
          // A move or deletion can finish while this IPC is pending.
          const ready = new Map(currentReady().map((m) => [m.id, m] as const));
          ready.set(material.id, material);
          update(id, { ready: [...ready.values()] });
        }
        void notify(() => observers.get(id)?.onImported?.(material));
      } catch (error) {
        failures.push({ path, error });
        update(id, { failures: [...failures] });
        void notify(() => observers.get(id)?.onFailure?.(error));
      } finally {
        listening = false;
        if (index + 1 < paths.length && !refreshing && Date.now() >= nextRefresh) {
          nextRefresh = Date.now() + 1000;
          refreshing = invalidateQueryKeys(qc, [["materials"], ["courses"]])
            .catch(refreshError)
            .finally(() => { refreshing = undefined; });
        }
      }
    }
    await refreshing;
    await invalidateAfterMaterialOrCourseMutation(qc, { includeUsage: true }).catch(refreshError);
    update(id, { state: "completed", progress: null });
    const ready = currentReady();
    if (ready.length) void notify(() => observers.get(id)?.onComplete?.([...ready]));
    if (!failures.length) observers.delete(id);
  }

  async function drain() {
    if (working) return;
    working = true;
    try {
      while (pending.length) {
        const batch = pending.shift()!;
        await run(batch);
      }
    } finally {
      working = false;
    }
  }

  function prepend(batch: ImportBatch) {
    batches.setState((all) => {
      let successes = 0;
      return [
        batch,
        ...all.filter((b) => b.id !== batch.id && (
          b.state !== "completed" || b.failures.length || b.bundling || ++successes < 10
        )),
      ];
    }, true);
  }

  function submit(input: ImportInput & ImportObserver): number | undefined {
    if (!input.paths.length || workspace.getState().restoring) return;
    const id = nextId++;
    const { courseId, enableVision, paths, ...observer } = input;
    if (observer.owner?.current !== false) observers.set(id, observer);
    pending.push({ courseId, enableVision, paths: [...paths], id });
    prepend({
      id, courseId, enableVision, state: "queued", current: 0, total: paths.length,
      fileName: importFileName(paths[0]), progress: null, failures: [], ready: [], bundling: false,
    });
    void drain();
    return id;
  }

  // Vault sync and quick clip complete outside the file worker.
  function addCompleted(courseId: string | null, materials: Material[]) {
    if (workspace.getState().restoring || !materials.length) return;
    const ready = [...new Map(materials.map((m) => [m.id, m] as const)).values()];
    prepend({
      id: nextId++, courseId, enableVision: false, state: "completed",
      current: ready.length, total: ready.length, fileName: ready[ready.length - 1].title,
      progress: null, failures: [], ready, bundling: false,
    });
  }

  function completed(id: number) {
    if (workspace.getState().restoring) return;
    return batches.getState().find((b) => b.id === id && b.state === "completed" && !b.bundling);
  }

  function dismiss(id: number) {
    if (!completed(id)) return;
    observers.delete(id);
    batches.setState((all) => all.filter((b) => b.id !== id), true);
  }

  function retry(id: number) {
    const batch = completed(id);
    if (!batch?.failures.length) return;
    const paths = batch.failures.map((f) => f.path);
    pending.push({ id, paths, courseId: batch.courseId, enableVision: batch.enableVision });
    prepend({
      ...batch, state: "queued", current: 0, total: paths.length,
      fileName: importFileName(paths[0]), progress: null, failures: [],
    });
    void drain();
  }

  function beginBundle(id: number): boolean {
    const batch = completed(id);
    if (!batch?.ready.length || batch.courseId !== null) return false;
    update(id, { bundling: true });
    return true;
  }

  function endBundle(id: number, courseId: string | null) {
    const batch = batches.getState().find((b) => b.id === id && b.bundling);
    if (!batch) return;
    if (courseId === null) {
      update(id, { bundling: false });
      return;
    }
    observers.delete(id);
    update(id, { courseId, bundling: false, ready: batch.ready.map((m) => ({ ...m, courseId })) });
  }

  return { batches, workspace, prepare, beginRestore, detach, submit, dismiss, retry, forgetMaterial,
    beginBundle, endBundle, addCompleted };
}

const queues = new WeakMap<QueryClient, ReturnType<typeof createImportQueue>>();

export function materialImportQueue(qc: QueryClient) {
  let queue = queues.get(qc);
  if (!queue) {
    queue = createImportQueue(qc);
    queues.set(qc, queue);
  }
  return queue;
}
