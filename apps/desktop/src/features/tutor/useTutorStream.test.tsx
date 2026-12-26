import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as ipc from "@/lib/ipc";
import { createTestQueryClient } from "@/test/testUtils";
import { useTutorStream } from "./useTutorStream";

const input = { sessionId: "lecture", content: "Explain this", targetPage: 3, contextSnippet: "page 3" };
const ack = { streamId: "stream", userMessageId: "q", assistantMessageId: "a" };
const next = { streamId: "next", userMessageId: "q2", assistantMessageId: "a2" };
const event = { streamId: ack.streamId, sessionId: input.sessionId, messageId: ack.assistantMessageId };
const done = { ...event, content: "Partial", cancelled: true, citations: [], usage: null };

function setup() {
  const client = createTestQueryClient();
  const listen = vi.spyOn(ipc, "listenLlmEvents").mockResolvedValue(() => {});
  const send = vi.spyOn(ipc.api, "tutorSend").mockResolvedValue(next);
  const cancel = vi.spyOn(ipc.api, "tutorCancel").mockResolvedValue();
  const { result } = renderHook(useTutorStream, {
    wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>,
  });
  return { result, send, cancel, events: listen.mock.calls[0][0] };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("stopping tutor replies", () => {
  it("waits for the matching terminal event before retrying, ignoring repeated stops and late tokens", async () => {
    const { result, send, cancel, events } = setup();
    send.mockResolvedValueOnce(ack);
    await act(async () => { await result.current.sendMessage(input); });
    act(() => events.onDelta?.({ ...event, delta: "Partial", reasoningDelta: null }));
    await act(async () => { await result.current.cancelStream(); await result.current.cancelStream(); });
    expect(cancel).toHaveBeenCalledTimes(1);
    expect(result.current.isStreaming).toBe(false);
    expect(result.current.pendingTurn?.stopping).toBe(true);
    const retry = { ...input, replaceFromMessageId: "q", expectedLastMessageId: "a" };
    let queued!: Promise<unknown>;
    await act(async () => {
      queued = result.current.sendMessage(retry);
      events.onDelta?.({ ...event, delta: "late", reasoningDelta: null });
      events.onDone?.({ ...done, streamId: "other" });
    });
    expect(send).toHaveBeenCalledTimes(1);
    expect(result.current.pendingTurn?.assistantContent).toBe("Partial");
    await act(async () => { events.onDone?.(done); await queued; });
    expect(send).toHaveBeenLastCalledWith(retry);
    expect(result.current.streamId).toBe("next");
    expect(result.current.pendingTurn?.stopping).toBeFalsy();
  });

  it("handles a terminal event that arrived before the send acknowledgement", async () => {
    const { result, send, events } = setup();
    let resolve!: (value: ipc.TutorSendResult) => void;
    send.mockReturnValueOnce(new Promise(done => { resolve = done; }));
    let first!: Promise<unknown>;
    act(() => { first = result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    await act(async () => {
      events.onDone?.({ ...done, content: "Already finished", cancelled: false });
      resolve(ack);
      await first;
    });
    expect(result.current.pendingTurn).toMatchObject({
      userMessageId: "q", assistantContent: "Already finished", done: true, stopped: false,
    });
    expect(result.current.pendingTurn?.stopping).toBeFalsy();
  });

  it("unlocks after a cancelled stream reports an error", async () => {
    const { result, send, events } = setup();
    send.mockResolvedValueOnce(ack);
    await act(async () => { await result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    act(() => events.onError?.({ ...event, code: "cancelled", message: "Cancelled" }));
    expect(result.current.pendingTurn?.stopping).toBeFalsy();
    expect(result.current.pendingTurn?.stopped).toBe(true);
    expect(result.current.streamError).toBeNull();
    await act(async () => { await result.current.sendMessage(input); });
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("abandons a queued follow-up on session change and ignores the old termination", async () => {
    const { result, send, events } = setup();
    send.mockResolvedValueOnce(ack);
    await act(async () => { await result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    await act(async () => {
      const old = result.current.sendMessage(input);
      result.current.resetStream();
      await result.current.sendMessage({ ...input, sessionId: "other" });
      events.onDone?.(done);
      await old;
    });
    expect(send).toHaveBeenCalledTimes(2);
    expect(result.current.pendingTurn).toMatchObject({ sessionId: "other", done: false });
  });

  it("does not delay a different session while the previous one is stopping", async () => {
    const { result, send, events } = setup();
    send.mockResolvedValueOnce(ack);
    await act(async () => { await result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    let sent!: Promise<unknown>;
    act(() => { sent = result.current.sendMessage({ ...input, sessionId: "other" }); });
    expect(send).toHaveBeenCalledTimes(2);
    await act(async () => { await sent; events.onDone?.(done); });
    expect(result.current.pendingTurn).toMatchObject({ sessionId: "other", done: false });
  });

  it("keeps the running reply cancellable if the cancellation command fails", async () => {
    const { result, send, cancel, events } = setup();
    send.mockResolvedValueOnce(ack);
    cancel.mockRejectedValueOnce(new Error("IPC failed"));
    await act(async () => { await result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    expect(result.current.isStreaming).toBe(true);
    expect(result.current.streamError).toContain("IPC failed");
    act(() => events.onDelta?.({ ...event, delta: "still active", reasoningDelta: null }));
    expect(result.current.pendingTurn?.assistantContent).toBe("still active");
    await act(async () => { await result.current.cancelStream(); });
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it("allows another send if the terminal event was lost", async () => {
    vi.useFakeTimers();
    const { result, send } = setup();
    send.mockResolvedValueOnce(ack);
    await act(async () => { await result.current.sendMessage(input); });
    await act(async () => { await result.current.cancelStream(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
    expect(result.current.pendingTurn?.stopping).toBeFalsy();
    await act(async () => { await result.current.sendMessage(input); });
    expect(result.current.streamId).toBe("next");
  });
});
