import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useErrorText } from "@/lib/errors";
import {
  api,
  listenLlmEvents,
  type LlmDeltaPayload,
  type LlmDonePayload,
  type LlmErrorPayload,
  type ResolvedChunk,
  type TutorMessage,
  type TutorSendInput,
  type TutorSessionDetail,
} from "@/lib/ipc";

const DELTA_FLUSH_MS = 16;
const STOP_TIMEOUT_MS = 5000;

interface PendingStop {
  streamId?: string;
  settled: Promise<void>;
  release: () => void;
  timer?: number;
}

export interface PendingTutorTurn {
  // Stable across the optimistic -> acknowledged ID transition, unique per surface.
  run?: symbol;
  sessionId: string;
  userMessageId: string;
  assistantMessageId: string;
  userContent: string;
  contextSnippet: string | null;
  targetPage?: number;
  stopped?: boolean;
  stopping?: boolean;
  assistantContent: string;
  progress?: LlmDeltaPayload["progress"];
  contextTrimmed?: boolean;
  reasoning: string;
  citations: ResolvedChunk[];
  autoSelectedSkillIds?: string[];
  error: string | null;
  done: boolean;
}

// Both tutor surfaces share React Query, but each has its own streaming overlay.
export function notifyTutorHistoryChange(sessionId: string) {
  window.dispatchEvent(new CustomEvent("knowstar:tutor-history-changed", { detail: sessionId }));
}

export function useTutorStream() {
  const qc = useQueryClient();
  const errorText = useErrorText();
  const errorTextRef = useRef(errorText);
  errorTextRef.current = errorText;

  const [streamId, setStreamId] = useState<string | null>(null);
  const [isStreaming, setIsStreaming] = useState(false);
  const [pendingTurn, setPendingTurn] = useState<PendingTutorTurn | null>(null);
  const [streamError, setStreamError] = useState<string | null>(null);

  const activeStreamIdRef = useRef<string | null>(null);
  const streamEpochRef = useRef(0);
  const inFlightSendEpochRef = useRef<number | null>(null);
  const bufferedEventsRef = useRef<
    Map<
      string,
      Array<
        | { type: "delta"; payload: LlmDeltaPayload }
        | { type: "done"; payload: LlmDonePayload }
        | { type: "error"; payload: LlmErrorPayload }
      >
    >
  >(new Map());
  const cancelledStreamIdsRef = useRef<Set<string>>(new Set());
  const stoppingRef = useRef<PendingStop | null>(null);
  const mountedRef = useRef(true);
  const activeSessionIdRef = useRef<string | null>(null);
  const activeMessageIdRef = useRef<string | null>(null);
  const pendingDeltaRef = useRef("");
  const pendingReasoningRef = useRef("");
  const hasFlushedFirstDeltaRef = useRef(false);
  const flushTimerRef = useRef<number | null>(null);

  const clearPendingDeltas = useCallback(() => {
    if (flushTimerRef.current !== null) {
      window.clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    pendingDeltaRef.current = "";
    pendingReasoningRef.current = "";
    hasFlushedFirstDeltaRef.current = false;
  }, []);

  const flushPendingDeltas = useCallback(() => {
    if (flushTimerRef.current !== null) {
      window.clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    const contentDelta = pendingDeltaRef.current;
    const reasoningDelta = pendingReasoningRef.current;
    if (!contentDelta && !reasoningDelta) return;
    pendingDeltaRef.current = "";
    pendingReasoningRef.current = "";
    setPendingTurn((prev) =>
      prev
        ? {
            ...prev,
            assistantContent: contentDelta
              ? prev.assistantContent + contentDelta
              : prev.assistantContent,
            reasoning: reasoningDelta
              ? prev.reasoning + reasoningDelta
              : prev.reasoning,
          }
        : prev,
    );
  }, []);

  const scheduleFlush = useCallback(() => {
    if (flushTimerRef.current !== null) return;
    flushTimerRef.current = window.setTimeout(() => {
      flushTimerRef.current = null;
      flushPendingDeltas();
    }, DELTA_FLUSH_MS);
  }, [flushPendingDeltas]);

  const releaseStop = useCallback((id?: string) => {
    const stop = stoppingRef.current;
    if (!stop || (id && stop.streamId !== id)) return;
    stoppingRef.current = null;
    window.clearTimeout(stop.timer);
    stop.release();
    if (id) setPendingTurn(prev => prev?.stopping ? { ...prev, stopping: false, stopped: true } : prev);
  }, []);

  const resetStream = useCallback(() => {
    streamEpochRef.current += 1;
    inFlightSendEpochRef.current = null;
    bufferedEventsRef.current.clear();
    cancelledStreamIdsRef.current.clear();
    releaseStop();
    activeSessionIdRef.current = null;
    clearPendingDeltas();
    const activeId = activeStreamIdRef.current;
    activeStreamIdRef.current = null;
    setStreamId(null);
    setIsStreaming(false);
    setPendingTurn(null);
    setStreamError(null);
    if (activeId) {
      void api.tutorCancel(activeId).catch(() => {});
    }
  }, [clearPendingDeltas, releaseStop]);

  useEffect(() => {
    const clearOverlay = (event: Event) => {
      if (activeSessionIdRef.current !== (event as CustomEvent<string>).detail) return;
      if (!activeStreamIdRef.current && inFlightSendEpochRef.current === null) {
        releaseStop();
        setPendingTurn(null);
        setStreamError(null);
        cancelledStreamIdsRef.current.clear();
      }
    };
    window.addEventListener("knowstar:tutor-history-changed", clearOverlay);
    return () => window.removeEventListener("knowstar:tutor-history-changed", clearOverlay);
  }, [releaseStop]);

  // tutor_cancel signals cancellation. The Rust session lock stays held until
  // the final answer (or the removal of its placeholder) has been persisted.
  const stopAcknowledgedStream = useCallback(async (id: string, userId?: string) => {
    const stop = stoppingRef.current;
    if (!stop) return;
    stop.streamId = id;
    cancelledStreamIdsRef.current.add(id);
    const queryKey = ["tutorSession", activeSessionIdRef.current];
    stop.timer = window.setTimeout(() => {
      releaseStop(id);
      void qc.invalidateQueries({ queryKey });
    }, STOP_TIMEOUT_MS);
    try {
      await api.tutorCancel(id);
    } catch (error) {
      if (stoppingRef.current !== stop) return;
      cancelledStreamIdsRef.current.delete(id);
      activeStreamIdRef.current = id;
      releaseStop();
      setStreamId(id);
      setIsStreaming(true);
      setStreamError(errorTextRef.current(error));
      setPendingTurn(prev => prev ? { ...prev, done: false, stopped: false, stopping: false } : prev);
      return;
    }
    void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
    void qc.invalidateQueries({ queryKey: ["usageSummary"] });
    if (stoppingRef.current !== stop) return;
    await qc.invalidateQueries({ queryKey });
    // A refresh can beat the terminal event. The user is only last once the
    // paired assistant placeholder has been deleted in the database.
    const fresh = qc.getQueryState<TutorSessionDetail>(queryKey);
    if (userId && !fresh?.isInvalidated && fresh?.data?.messages.at(-1)?.id === userId) {
      releaseStop(id);
    }
  }, [qc, releaseStop]);

  const cancelStream = useCallback(async () => {
    const activeId = activeStreamIdRef.current;
    if (stoppingRef.current || (!activeId && inFlightSendEpochRef.current === null)) return;
    let release!: () => void;
    const settled = new Promise<void>(resolve => { release = resolve; });
    stoppingRef.current = { settled, release };
    flushPendingDeltas();
    activeStreamIdRef.current = null;
    setStreamId(null);
    setIsStreaming(false);
    setStreamError(null);
    setPendingTurn(prev => prev && !prev.done ? { ...prev, done: true, stopping: true } : prev);
    if (activeId) await stopAcknowledgedStream(activeId, pendingTurn?.userMessageId);
  }, [flushPendingDeltas, pendingTurn?.userMessageId, stopAcknowledgedStream]);

  // A stream can emit before its IPC acknowledgement. Filter by session then,
  // and require the confirmed answer ID when replaying or handling live events.
  const matchesTurn = useCallback((event: LlmDeltaPayload | LlmDonePayload | LlmErrorPayload) =>
    event.sessionId === activeSessionIdRef.current &&
    (activeMessageIdRef.current === null || event.messageId === activeMessageIdRef.current), []);

  const processDelta = useCallback(
    (payload: LlmDeltaPayload) => {
      if (!matchesTurn(payload) || cancelledStreamIdsRef.current.has(payload.streamId)) {
        return;
      }
      if (activeStreamIdRef.current && payload.streamId === activeStreamIdRef.current) {
        const { progress } = payload;
        if (progress) {
          setPendingTurn(prev => prev && !prev.done ? {
            ...prev,
            progress,
            contextTrimmed: progress.phase === "generating" ? progress.contextTrimmed : prev.contextTrimmed,
          } : prev);
        }
        if (payload.delta) {
          pendingDeltaRef.current += payload.delta;
        }
        if (payload.reasoningDelta) {
          pendingReasoningRef.current += payload.reasoningDelta;
        }
        if (payload.delta || payload.reasoningDelta) {
          if (!hasFlushedFirstDeltaRef.current) {
            hasFlushedFirstDeltaRef.current = true;
            flushPendingDeltas();
          } else {
            scheduleFlush();
          }
        }
        return;
      }
      if (
        !activeStreamIdRef.current &&
        inFlightSendEpochRef.current !== null &&
        inFlightSendEpochRef.current === streamEpochRef.current
      ) {
        const queue = bufferedEventsRef.current.get(payload.streamId) ?? [];
        queue.push({ type: "delta", payload });
        bufferedEventsRef.current.set(payload.streamId, queue);
      }
    },
    [flushPendingDeltas, matchesTurn, scheduleFlush],
  );

  const processDone = useCallback(
    (payload: LlmDonePayload) => {
      if (!matchesTurn(payload)) return;
      const wasCancelled = cancelledStreamIdsRef.current.has(payload.streamId);
      const isActive =
        Boolean(activeStreamIdRef.current) && payload.streamId === activeStreamIdRef.current;

      if (!isActive && !wasCancelled) {
        if (
          !activeStreamIdRef.current &&
          inFlightSendEpochRef.current !== null &&
          inFlightSendEpochRef.current === streamEpochRef.current
        ) {
          const queue = bufferedEventsRef.current.get(payload.streamId) ?? [];
          queue.push({ type: "done", payload });
          bufferedEventsRef.current.set(payload.streamId, queue);
        }
        return;
      }

      if (wasCancelled) {
        cancelledStreamIdsRef.current.delete(payload.streamId);
        releaseStop(payload.streamId);
      }
      if (isActive) {
        flushPendingDeltas();
        activeStreamIdRef.current = null;
        setStreamId(null);
        setIsStreaming(false);
      }

      setPendingTurn((prev) => {
        if (
          !prev ||
          prev.sessionId !== payload.sessionId ||
          prev.assistantMessageId !== payload.messageId
        ) {
          return prev;
        }
        const finalContent =
          payload.content !== undefined && payload.content !== null
            ? payload.content
            : prev.assistantContent;
        const finalCitations = payload.citations ?? prev.citations;
        const autoSelectedSkillIds =
          payload.autoSelectedSkillIds && payload.autoSelectedSkillIds.length > 0
            ? payload.autoSelectedSkillIds
            : (prev.autoSelectedSkillIds ?? []);

        return {
          ...prev,
          assistantContent: finalContent,
          citations: finalCitations,
          autoSelectedSkillIds,
          stopped: payload.cancelled,
          done: true,
        };
      });

      qc.setQueryData<TutorSessionDetail>(["tutorSession", payload.sessionId], (old) => {
        if (!old) return old;
        const existingMsg = old.messages.find((m) => m.id === payload.messageId);
        const finalContent =
          payload.content !== undefined && payload.content !== null
            ? payload.content
            : (existingMsg?.content ?? "");
        const finalCitations = payload.citations ?? existingMsg?.citations ?? [];
        const autoSelectedSkillIds =
          payload.autoSelectedSkillIds && payload.autoSelectedSkillIds.length > 0
            ? payload.autoSelectedSkillIds
            : existingMsg?.autoSelectedSkillIds;

        if (payload.cancelled && !finalContent.trim()) {
          return {
            ...old,
            messages: old.messages.filter((m) => m.id !== payload.messageId),
          };
        }

        const nextMessages: TutorMessage[] = old.messages.map((m) =>
          m.id === payload.messageId
            ? {
                ...m,
                content: finalContent,
                citations: finalCitations,
                citationsJson: JSON.stringify(finalCitations),
                tokenIn: payload.usage?.promptTokens ?? m.tokenIn,
                tokenOut: payload.usage?.completionTokens ?? m.tokenOut,
                ...(autoSelectedSkillIds ? { autoSelectedSkillIds } : {}),
              }
            : m,
        );
        const hasAssistant = nextMessages.some((m) => m.id === payload.messageId);
        if (!hasAssistant && finalContent) {
          nextMessages.push({
            id: payload.messageId,
            sessionId: payload.sessionId,
            role: "assistant",
            content: finalContent,
            citations: finalCitations,
            citationsJson: JSON.stringify(finalCitations),
            contextSnippet: null,
            tokenIn: payload.usage?.promptTokens ?? 0,
            tokenOut: payload.usage?.completionTokens ?? 0,
            createdAt: new Date().toISOString(),
            ...(autoSelectedSkillIds ? { autoSelectedSkillIds } : {}),
          });
        }
        return {
          ...old,
          messages: nextMessages,
        };
      });

      void qc.invalidateQueries({ queryKey: ["tutorSession", payload.sessionId] });
      void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      void qc.invalidateQueries({ queryKey: ["usageSummary"] });
      void qc.invalidateQueries({ queryKey: ["providerBalance"] });
    },
    [flushPendingDeltas, matchesTurn, qc, releaseStop],
  );

  const processError = useCallback(
    (payload: LlmErrorPayload) => {
      if (!matchesTurn(payload)) return;
      const wasCancelled = cancelledStreamIdsRef.current.has(payload.streamId);
      const isActive =
        Boolean(activeStreamIdRef.current) && payload.streamId === activeStreamIdRef.current;

      if (!isActive && !wasCancelled) {
        if (
          !activeStreamIdRef.current &&
          inFlightSendEpochRef.current !== null &&
          inFlightSendEpochRef.current === streamEpochRef.current
        ) {
          const queue = bufferedEventsRef.current.get(payload.streamId) ?? [];
          queue.push({ type: "error", payload });
          bufferedEventsRef.current.set(payload.streamId, queue);
        }
        return;
      }

      if (wasCancelled) {
        cancelledStreamIdsRef.current.delete(payload.streamId);
        releaseStop(payload.streamId);
        void qc.invalidateQueries({ queryKey: ["tutorSession", payload.sessionId] });
        return;
      }

      flushPendingDeltas();
      activeStreamIdRef.current = null;
      setStreamId(null);
      setIsStreaming(false);
      const msg = errorTextRef.current({ code: payload.code, message: payload.message });
      setStreamError(msg);
      setPendingTurn((prev) => (prev ? { ...prev, error: msg, done: true } : prev));
      void qc.invalidateQueries({ queryKey: ["tutorSession", payload.sessionId] });
      void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
    },
    [flushPendingDeltas, matchesTurn, qc, releaseStop],
  );

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;

    void listenLlmEvents({
      onDelta: processDelta,
      onDone: processDone,
      onError: processError,
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [processDelta, processDone, processError]);

  useEffect(() => {
    mountedRef.current = true;
    const bufferedEvents = bufferedEventsRef.current;
    const cancelledIds = cancelledStreamIdsRef.current;
    return () => {
      mountedRef.current = false;
      streamEpochRef.current += 1;
      inFlightSendEpochRef.current = null;
      bufferedEvents.clear();
      cancelledIds.clear();
      releaseStop();
      clearPendingDeltas();
      const activeId = activeStreamIdRef.current;
      activeStreamIdRef.current = null;
      if (activeId) {
        void api.tutorCancel(activeId).catch(() => {});
      }
    };
  }, [clearPendingDeltas, releaseStop]);

  const sendMessage = useCallback(
    async (input: TutorSendInput, queuedRun?: symbol) => {
      const text = input.content.trim();
      if (!text) return null;
      const run = queuedRun ?? Symbol();
      if (stoppingRef.current && activeSessionIdRef.current !== input.sessionId) resetStream();
      const epoch = streamEpochRef.current;
      if (stoppingRef.current) {
        await stoppingRef.current.settled;
        if (!mountedRef.current || epoch !== streamEpochRef.current) return null;
      }
      if (
        activeStreamIdRef.current ||
        inFlightSendEpochRef.current === streamEpochRef.current
      ) {
        return null;
      }
      clearPendingDeltas();
      bufferedEventsRef.current.clear();
      setStreamError(null);
      setIsStreaming(true);
      inFlightSendEpochRef.current = epoch;
      activeSessionIdRef.current = input.sessionId;
      activeMessageIdRef.current = null;

      const optimisticUserMsgId = `pending-user-${Date.now()}`;
      const optimisticAstMsgId = `pending-ast-${Date.now()}`;
      const optimistic: PendingTutorTurn = {
        run,
        sessionId: input.sessionId,
        userMessageId: optimisticUserMsgId,
        assistantMessageId: optimisticAstMsgId,
        userContent: text,
        contextSnippet: input.contextSnippet ?? null,
        targetPage: input.targetPage,
        assistantContent: "",
        reasoning: "",
        citations: [],
        autoSelectedSkillIds: [],
        error: null,
        done: false,
      };
      // Keep the original exchange intact until the backend commits an edit.
      if (!input.replaceFromMessageId) setPendingTurn(optimistic);

      try {
        const res = await api.tutorSend({ ...input, content: text });
        const queryKey = ["tutorSession", input.sessionId];
        if (epoch === streamEpochRef.current) {
          // An immediate done event may precede the first refetch. Insert the
          // actual question first so a reply never jumps above its question.
          if (input.replaceFromMessageId) void qc.cancelQueries({ queryKey });
          qc.setQueryData<TutorSessionDetail>(queryKey, (old) => {
            if (!old || old.messages.some(m => m.id === res.userMessageId)) return old;
            const index = input.replaceFromMessageId
              ? old.messages.findIndex(m => m.id === input.replaceFromMessageId)
              : -1;
            const messages = index < 0 ? old.messages : old.messages.slice(0, index);
            const user: TutorMessage = {
              id: res.userMessageId,
              sessionId: input.sessionId,
              role: "user",
              content: text,
              citations: [],
              citationsJson: null,
              contextSnippet: input.contextSnippet ?? null,
              targetPage: input.targetPage,
              tokenIn: 0,
              tokenOut: 0,
              createdAt: new Date().toISOString(),
            };
            return { ...old, messages: [...messages, user] };
          });
        }
        if (input.replaceFromMessageId) {
          notifyTutorHistoryChange(input.sessionId);
          void qc.invalidateQueries({ queryKey });
        }
        if (inFlightSendEpochRef.current === epoch) {
          inFlightSendEpochRef.current = null;
        }
        if (epoch !== streamEpochRef.current) {
          bufferedEventsRef.current.delete(res.streamId);
          void api.tutorCancel(res.streamId).catch(() => {});
          return null;
        }
        activeMessageIdRef.current = res.assistantMessageId;
        const stopping = !!stoppingRef.current;
        if (!stopping) {
          activeStreamIdRef.current = res.streamId;
          setStreamId(res.streamId);
        }
        setPendingTurn({
          ...optimistic,
          userMessageId: res.userMessageId,
          assistantMessageId: res.assistantMessageId,
          done: stopping,
          stopping,
        });
        if (stopping) void stopAcknowledgedStream(res.streamId, res.userMessageId);

        const buffered = bufferedEventsRef.current.get(res.streamId);
        bufferedEventsRef.current.clear();
        if (buffered && buffered.length > 0) {
          for (const ev of buffered) {
            if (ev.type === "delta") {
              processDelta(ev.payload);
            } else if (ev.type === "done") {
              processDone(ev.payload);
            } else {
              processError(ev.payload);
            }
          }
        }
        return res;
      } catch (err) {
        if (inFlightSendEpochRef.current === epoch) {
          inFlightSendEpochRef.current = null;
        }
        if (epoch !== streamEpochRef.current) return null;
        releaseStop();
        bufferedEventsRef.current.clear();
        clearPendingDeltas();
        const msg = errorTextRef.current(err);
        setStreamError(msg);
        setIsStreaming(false);
        if (input.replaceFromMessageId) {
          void qc.invalidateQueries({ queryKey: ["tutorSession", input.sessionId] });
        } else if (queuedRun) {
          // A rejected follow-up is still editable in the queue. A second
          // retry action in the history could send it twice.
          setPendingTurn(prev => prev?.run === queuedRun ? null : prev);
        } else {
          setPendingTurn((prev) => (prev ? { ...prev, error: msg, done: true, stopping: false } : prev));
        }
        return null;
      }
    },
    [clearPendingDeltas, processDelta, processDone, processError, qc, releaseStop, resetStream, stopAcknowledgedStream],
  );

  return {
    streamId,
    isStreaming,
    pendingTurn,
    streamError,
    sendMessage,
    cancelStream,
    resetStream,
  };
}
