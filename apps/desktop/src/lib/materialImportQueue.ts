import type { QueryClient } from "@tanstack/react-query";
import { createStore } from "zustand/vanilla";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import { invalidateQueryKeys } from "@/lib/learningCacheSync";

type Failure = { path: string; error: unknown };

interface ImportRequest {
  courseId: string | null;
  enableVision: boolean;
  paths: string[];
  onStart?: (path: string) => void;
  onEvent?: (event: ImportEvent) => void;
  onImported?: (material: Material) => void;
  onFailure?: (error: unknown) => void;
  onComplete?: (materials: Material[]) => void;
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
  const pending: Array<ImportRequest & { id: number }> = [];
  let working = false;
  let nextId = 1;

  function update(id: number, change: Partial<ImportBatch>) {
    batches.setState((all) => all.map((b) => b.id === id ? { ...b, ...change } : b), true);
  }

  async function run(batch: ImportRequest & { id: number }) {
    const { id, paths, courseId, enableVision } = batch;
    const ready = new Map<string, Material>();
    const failures: Failure[] = [];
    for (const [index, path] of paths.entries()) {
      update(id, { state: "running", current: index + 1, fileName: importFileName(path), progress: null });
      batch.onStart?.(path);
      let listening = true;
      try {
        const material = await api.materialImport({ path, courseId, enableVision }, (event) => {
          if (!listening) return;
          if (event.type === "progress") update(id, { progress: event });
          batch.onEvent?.(event);
        });
        if (material.parseStatus === "ready") ready.set(material.id, material);
        batch.onImported?.(material);
      } catch (error) {
        failures.push({ path, error });
        update(id, { failures: [...failures] });
        batch.onFailure?.(error);
      } finally {
        listening = false;
        await invalidateQueryKeys(qc, [
          ["materials"], ["courses"], ["usageSummary"], ["providerBalance"], ["homeDashboardSummary"],
        ]);
      }
    }
    update(id, { state: "completed", progress: null });
    if (ready.size) batch.onComplete?.([...ready.values()]);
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

  function submit(input: ImportRequest) {
    if (!input.paths.length) return;
    const id = nextId++;
    const { courseId, enableVision, paths } = input;
    pending.push({ ...input, paths: [...paths], id });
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
    batches.setState((all) => all.filter((b) => b.id !== id || b.state !== "completed"), true);
  }

  function retry(id: number) {
    const batch = batches.getState().find((b) => b.id === id);
    if (!batch?.failures.length || batch.state !== "completed") return;
    dismiss(id);
    submit({
      courseId: batch.courseId, enableVision: batch.enableVision,
      paths: batch.failures.map((failure) => failure.path),
    });
  }

  return { batches, submit, dismiss, retry };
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
