import type { QueryClient } from "@tanstack/react-query";
import { createStore } from "zustand/vanilla";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import { invalidateQueryKeys } from "@/lib/learningCacheSync";

type Failure = { path: string; error: unknown };

interface ImportObserver {
  owner?: { current: boolean };
  onStart?: (path: string) => void;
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
    if (preparing || working || pending.length || workspace.getState().restoring) return null;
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

  async function run(batch: ImportInput & { id: number }) {
    const { id, paths, courseId, enableVision } = batch;
    const ready = new Map<string, Material>();
    const failures: Failure[] = [];
    for (const [index, path] of paths.entries()) {
      update(id, { state: "running", current: index + 1, fileName: importFileName(path), progress: null });
      void notify(() => observers.get(id)?.onStart?.(path));
      let listening = true;
      try {
        const material = await api.materialImport({ path, courseId, enableVision }, (event) => {
          if (!listening) return;
          if (event.type === "progress") update(id, { progress: event });
          void notify(() => observers.get(id)?.onEvent?.(event));
        });
        if (material.parseStatus === "ready") ready.set(material.id, material);
        void notify(() => observers.get(id)?.onImported?.(material));
      } catch (error) {
        failures.push({ path, error });
        update(id, { failures: [...failures] });
        void notify(() => observers.get(id)?.onFailure?.(error));
      } finally {
        listening = false;
        await invalidateQueryKeys(qc, [
          ["materials"], ["courses"], ["usageSummary"], ["providerBalance"], ["homeDashboardSummary"],
        ]);
      }
    }
    update(id, { state: "completed", progress: null });
    if (ready.size) void notify(() => observers.get(id)?.onComplete?.([...ready.values()]));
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

  function submit(input: ImportInput & ImportObserver) {
    if (!input.paths.length || workspace.getState().restoring) return;
    const id = nextId++;
    const { courseId, enableVision, paths, ...observer } = input;
    if (observer.owner?.current !== false) observers.set(id, observer);
    pending.push({ courseId, enableVision, paths: [...paths], id });
    batches.setState((all) => {
      // Retain recent summaries, without dropping unresolved failures.
      let successes = 0;
      return [
        { id, courseId, enableVision, state: "queued", current: 0, total: paths.length,
          fileName: importFileName(paths[0]), progress: null, failures: [] },
        ...all.filter((b) => b.state !== "completed" || b.failures.length || ++successes < 10),
      ];
    }, true);
    void drain();
  }

  function dismiss(id: number) {
    if (!batches.getState().some((b) => b.id === id && b.state === "completed")) return;
    observers.delete(id);
    batches.setState((all) => all.filter((b) => b.id !== id || b.state !== "completed"), true);
  }

  function retry(id: number) {
    const batch = batches.getState().find((b) => b.id === id);
    if (!batch?.failures.length || batch.state !== "completed" || workspace.getState().restoring) return;
    const observer = observers.get(id);
    dismiss(id);
    submit({
      ...observer,
      courseId: batch.courseId, enableVision: batch.enableVision,
      paths: batch.failures.map((failure) => failure.path),
    });
  }

  return { batches, workspace, prepare, beginRestore, detach, submit, dismiss, retry };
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
