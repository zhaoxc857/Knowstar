import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, it, expect, vi } from "vitest";
import { api, type TaskView } from "@/lib/ipc";
import { decodeReviewQuote, type ReviewDraft, type ReviewQuote } from "@/lib/reviewIpc";
import draftFile from "@/lib/review-fixtures/draft.json";
import quoteFile from "@/lib/review-fixtures/quote.json";
import { createTestQueryClient } from "@/test/testUtils";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useReviewQuote } from "./useReviewQuote";

const a = draftFile as ReviewDraft;
const b = { ...a, outLang: "en-US" as const };
const reply = decodeReviewQuote(quoteFile);
const task = { id: "task1", status: "running" } as TaskView;
function deferred<T>() {
  let resolve!: (arg: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { resolve, reject, promise };
}
function setup(qc = createTestQueryClient()) {
  const onStarted = vi.fn();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
  const hook = renderHook(
    (draft: ReviewDraft | null) => useReviewQuote(draft, "session", onStarted),
    { wrapper, initialProps: a as ReviewDraft | null },
  );
  return { ...hook, qc, onStarted, workspace: materialImportQueue(qc).workspace };
}
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
});

it("accepts the third quote in A-B-A, ignores late A/B and invalidates all draft changes", async () => {
  const requests = [deferred<ReviewQuote>(), deferred<ReviewQuote>(), deferred<ReviewQuote>()];
  let i = 0;
  const estimate = vi.spyOn(api, "reviewEstimate").mockImplementation(() => requests[i++].promise);
  const { result, rerender } = setup();
  await waitFor(() => expect(estimate).toHaveBeenCalledOnce());
  rerender(b);
  await waitFor(() => expect(estimate).toHaveBeenCalledTimes(2));
  rerender(a);
  await waitFor(() => expect(estimate).toHaveBeenCalledTimes(3));
  await act(async () => requests[2].resolve({ ...reply, quoteId: "third" }));
  await waitFor(() => expect(result.current.canStart).toBe(true));
  await act(async () => {
    requests[0].resolve(reply);
    requests[1].resolve(reply);
  });
  expect(result.current.data?.quoteId).toBe("third");
  expect(estimate.mock.calls).toEqual([[a], [b], [a]]);
  const old = result.current.start;
  const start = vi.spyOn(api, "reviewStart");
  rerender({ ...a, addonSkillIds: ["extra"] });
  expect(result.current.canStart).toBe(false);
  expect(result.current.data).toBeUndefined();
  await act(async () => old());
  expect(start).not.toHaveBeenCalled();
  rerender(null);
  expect(result.current.canStart).toBe(false);
});

it("invalidates immediately on changed roles/providers, stale receipt refreshes without starting again", async () => {
  const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(reply);
  const start = vi
    .spyOn(api, "reviewStart")
    .mockRejectedValue({ code: "review_quote_stale", message: "stale" });
  const { result, qc } = setup();
  await waitFor(() => expect(result.current.canStart).toBe(true));
  for (const key of ["settings", "providers"]) {
    act(() => {
      qc.setQueryData([key], key === "settings" ? { roles: { main: "model" } } : [{ id: "other" }]);
    });
    expect(result.current.data).toBeUndefined();
    expect(result.current.canStart).toBe(false);
    await waitFor(() => expect(result.current.canStart).toBe(true));
  }
  await act(async () => result.current.start());
  expect(result.current.canStart).toBe(false);
  await waitFor(() => expect(estimate).toHaveBeenCalledTimes(4));
  expect(start).toHaveBeenCalledOnce();
});
it("debounces, times out and only retries an estimate on an explicit retry", async () => {
  vi.useFakeTimers();
  const estimate = vi
    .spyOn(api, "reviewEstimate")
    .mockImplementationOnce(() => new Promise(() => {}))
    .mockRejectedValue(new Error("offline"));
  const { result, rerender } = setup();
  rerender(b);
  rerender(a);
  await act(async () => vi.advanceTimersByTimeAsync(100));
  expect(estimate).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(60000));
  expect(estimate).toHaveBeenCalledOnce();
  expect(result.current.canStart).toBe(false);
  expect(result.current.error).toBeTruthy();
  act(() => result.current.invalidate());
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(estimate).toHaveBeenCalledTimes(2);
  expect(result.current.error).toEqual(new Error("offline"));
});
it.each(["unmount", "restore"])("does not open the drawer after %s", async (kind) => {
  const started = deferred<TaskView>();
  vi.spyOn(api, "reviewEstimate").mockResolvedValue(reply);
  const start = vi.spyOn(api, "reviewStart").mockReturnValue(started.promise);
  const { result, onStarted, unmount, workspace } = setup();
  await waitFor(() => expect(result.current.canStart).toBe(true));
  const confirm = result.current.start;
  act(() => {
    void confirm();
    void confirm();
  });
  expect(start).toHaveBeenCalledOnce();
  if (kind === "unmount") unmount();
  else workspace.setState({ generation: 1 });
  await act(async () => started.resolve(task));
  expect(onStarted).not.toHaveBeenCalled();
  expect(useTaskDrawerStore.getState().isOpen).toBe(false);
});

it.each(["success", "review_source_stale"])(
  "releases a remounted session after the old request returns %s",
  async (outcome) => {
    const started = deferred<TaskView>();
    const estimate = vi
      .spyOn(api, "reviewEstimate")
      .mockResolvedValueOnce(reply)
      .mockResolvedValue({ ...reply, quoteId: "fresh" });
    const start = vi.spyOn(api, "reviewStart").mockReturnValue(started.promise);
    const old = setup();
    const refresh = vi.spyOn(old.qc, "invalidateQueries");
    await waitFor(() => expect(old.result.current.canStart).toBe(true));
    act(() => void old.result.current.start());
    old.unmount();
    const next = setup(old.qc);
    expect(next.result.current.canStart).toBe(false);
    await act(async () => {
      if (outcome === "success") started.resolve(task);
      else started.reject({ code: outcome, message: "stale" });
    });
    expect(next.result.current.uncertain).toBe(false);
    expect(next.result.current.starting).toBe(false);
    await waitFor(() => expect(next.result.current.canStart).toBe(true));
    expect(next.result.current.data?.quoteId).toBe("fresh");
    expect(estimate).toHaveBeenCalledTimes(2);
    expect(refresh).toHaveBeenCalledWith({
      queryKey: [outcome === "success" ? "tasks" : "reviewSourceList"],
    });
    await act(async () => next.result.current.start(true));
    expect(start).toHaveBeenCalledOnce();
    expect(old.onStarted).not.toHaveBeenCalled();
    expect(next.onStarted).not.toHaveBeenCalled();
    expect(useTaskDrawerStore.getState().isOpen).toBe(false);
  },
);

it("blocks replay until an unmounted request is uncertain, then reuses its exact receipt", async () => {
  const started = deferred<TaskView>();
  const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(reply);
  const start = vi
    .spyOn(api, "reviewStart")
    .mockReturnValueOnce(started.promise)
    .mockResolvedValue(task);
  const old = setup();
  await waitFor(() => expect(old.result.current.canStart).toBe(true));
  act(() => void old.result.current.start());
  old.unmount();
  const next = setup(old.qc);
  await act(async () => next.result.current.start(true));
  expect(start).toHaveBeenCalledOnce();
  expect(next.result.current.starting).toBe(true);
  await act(async () => started.reject(new Error("connection lost")));
  expect(next.result.current.starting).toBe(false);
  expect(next.result.current.uncertain).toBe(true);
  expect(next.result.current.canStart).toBe(false);
  expect(start).toHaveBeenCalledOnce();
  expect(estimate).toHaveBeenCalledOnce();
  await act(async () => next.result.current.start(true));
  expect(start).toHaveBeenCalledTimes(2);
  expect(start.mock.calls[1][0]).toEqual(start.mock.calls[0][0]);
  expect(next.onStarted).toHaveBeenCalledWith(task);
  expect(old.onStarted).not.toHaveBeenCalled();
});
