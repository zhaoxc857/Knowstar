import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Material } from "./ipc";
import { createTestQueryClient } from "@/test/testUtils";
import { materialImportQueue } from "./materialImportQueue";

function ready(id: string, courseId: string | null): Material {
  return {
    id, courseId: courseId ?? "single-" + id, kind: "pdf", title: id, filePath: id,
    sha256: id, pageCount: 1, parseStatus: "ready", lang: null,
    visionUsed: false, visionSkippedReason: null, warnings: [], createdAt: 1, updatedAt: 1,
  };
}

describe("material import queue", () => {
  afterEach(() => vi.restoreAllMocks());

  it("retargets failed paths after bundle even when the observer has detached", async () => {
    const paths = Array.from({ length: 15 }, (_, i) => String(i + 1) + ".pdf");
    const failures = new Set(["4.pdf", "12.pdf"]);
    const send = vi.spyOn(api, "materialImport").mockImplementation(async ({ path, courseId }) => {
      if (failures.delete(path)) throw new Error("unavailable");
      return ready(path, courseId ?? null);
    });
    const queue = materialImportQueue(createTestQueryClient());
    const owner = { current: true };
    const id = queue.submit({ owner, paths, courseId: null, enableVision: false })!;
    const batch = () => queue.batches.getState().find((b) => b.id === id)!;
    queue.detach(owner);
    await vi.waitFor(() => expect(batch()?.state).toBe("completed"));
    expect(batch().ready.map((m) => m.id)).toEqual(paths.filter((p) => p !== "4.pdf" && p !== "12.pdf"));
    expect(queue.beginBundle(id)).toBe(true);
    expect(queue.beginBundle(id)).toBe(false);
    expect(queue.beginRestore()).toBeNull();
    queue.dismiss(id);
    queue.retry(id);
    expect(send).toHaveBeenCalledTimes(15);
    queue.endBundle(id, "new");
    expect(queue.beginBundle(id)).toBe(false);
    queue.retry(id);
    queue.retry(id);
    await vi.waitFor(() => expect(batch().state).toBe("completed"));
    expect(send).toHaveBeenCalledTimes(17);
    expect(send.mock.calls.slice(-2).map(([req]) => req)).toEqual([
      { path: "4.pdf", courseId: "new", enableVision: false },
      { path: "12.pdf", courseId: "new", enableVision: false },
    ]);
    expect(batch().failures).toEqual([]);
    expect(batch().ready).toHaveLength(15);
    expect(batch().ready.every((m) => m.courseId === "new")).toBe(true);
  });

  it("keeps a failed bundle standalone, deduplicates by id and fences other batches on restore", async () => {
    const send = vi.spyOn(api, "materialImport")
      .mockResolvedValueOnce(ready("a", null))
      .mockRejectedValueOnce(new Error("failed"))
      .mockResolvedValueOnce(ready("a", null))
      .mockResolvedValueOnce(ready("b", "other"))
      .mockResolvedValueOnce(ready("c", null));
    const queue = materialImportQueue(createTestQueryClient());
    const id = queue.submit({ paths: ["a", "c", "copy"], courseId: null, enableVision: false })!;
    const other = queue.submit({ paths: ["b"], courseId: "other", enableVision: false })!;
    const get = (key: number) => queue.batches.getState().find((b) => b.id === key)!;
    await vi.waitFor(() => expect(get(other)?.state).toBe("completed"));
    expect(get(id).ready.map((m) => m.id)).toEqual(["a"]);
    expect(queue.beginBundle(other)).toBe(false);
    expect(queue.beginBundle(id)).toBe(true);
    queue.endBundle(id, null);
    queue.retry(id);
    expect(queue.beginBundle(id)).toBe(false);
    await vi.waitFor(() => expect(get(id).state).toBe("completed"));
    expect(send.mock.calls.at(-1)?.[0]).toEqual({ courseId: null, path: "c", enableVision: false });
    expect(get(id).ready.map((m) => m.id)).toEqual(["a", "c"]);
    expect(get(other).courseId).toBe("other");
    const finish = queue.beginRestore()!;
    expect(queue.beginBundle(id)).toBe(false);
    finish(true);
    queue.endBundle(id, "stale");
    expect(queue.batches.getState()).toEqual([]);
  });
});
