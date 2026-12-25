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
  type Usage,
} from "@/lib/ipc";

const DELTA_FLUSH_MS = 16;

export interface PendingTutorTurn {
  sessionId: string;
  userMessageId: string;
  assistantMessageId: string;
  userContent: string;
  contextSnippet: string | null;
  assistantContent: string;
  reasoning: string;
  citations: ResolvedChunk[];
  autoSelectedSkillIds?: string[];
  error: string | null;
  done: boolean;
}

export function useTutorStream() {
  const qc = useQueryClient();
  const errorText = useErrorText();
  const errorTextRef = useRef(errorText);
  errorTextRef.current = errorText;

  const [streamId, setStreamId] = useState<string | null>(null);
  const [isStreaming, setIsStreaming] = useState(false);
  const [pendingTurn, setPendingTurn] = useState<PendingTutorTurn | null>(null);
  const [lastUsage, setLastUsage] = useState<Usage | null>(null);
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
  const cancelledInFlightEpochsRef = useRef<Set<number>>(new Set());
  const mountedRef = useRef(true);
  const activeSessionIdRef = useRef<string | null>(null);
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

  const resetStream = useCallback(() => {
    streamEpochRef.current += 1;
    inFlightSendEpochRef.current = null;
    bufferedEventsRef.current.clear();
    cancelledStreamIdsRef.current.clear();
    cancelledInFlightEpochsRef.current.clear();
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
  }, [clearPendingDeltas]);

  const cancelStream = useCallback(async () => {
    const inFlightEpoch = inFlightSendEpochRef.current;
    streamEpochRef.current += 1;
    inFlightSendEpochRef.current = null;
    bufferedEventsRef.current.clear();
    flushPendingDeltas();
    const activeId = activeStreamIdRef.current;
    const sessionIdForCancel = activeSessionIdRef.current;
    activeStreamIdRef.current = null;
    setStreamId(null);
    setIsStreaming(false);
    setPendingTurn((prev) => (prev ? { ...prev, done: true } : prev));
    if (activeId) {
      cancelledStreamIdsRef.current.add(activeId);
      try {
        await api.tutorCancel(activeId);
        if (sessionIdForCancel) {
          void qc.invalidateQueries({ queryKey: ["tutorSession", sessionIdForCancel] });
        }
        void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
        void qc.invalidateQueries({ queryKey: ["usageSummary"] });
      } catch {
        // Ignore cancel failures for already-finished streams
      }
    } else if (inFlightEpoch !== null) {
      cancelledInFlightEpochsRef.current.add(inFlightEpoch);
    }
  }, [flushPendingDeltas, qc]);

  const processDelta = useCallback(
    (payload: LlmDeltaPayload) => {
      if (cancelledStreamIdsRef.current.has(payload.streamId)) {
        return;
      }
      if (activeStreamIdRef.current && payload.streamId === activeStreamIdRef.current) {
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
    [flushPendingDeltas, scheduleFlush],
  );

  const processDone = useCallback(
    (payload: LlmDonePayload) => {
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
      }
      if (isActive) {
        flushPendingDeltas();
        activeStreamIdRef.current = null;
        setStreamId(null);
        setIsStreaming(false);
      }
      if (payload.usage) {
        setLastUsage(payload.usage);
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
    [flushPendingDeltas, qc],
  );

  const processError = useCallback(
    (payload: LlmErrorPayload) => {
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
    },
    [flushPendingDeltas, qc],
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
    const cancelledEpochs = cancelledInFlightEpochsRef.current;
    return () => {
      mountedRef.current = false;
      streamEpochRef.current += 1;
      inFlightSendEpochRef.current = null;
      bufferedEvents.clear();
      cancelledIds.clear();
      cancelledEpochs.clear();
      clearPendingDeltas();
      const activeId = activeStreamIdRef.current;
      activeStreamIdRef.current = null;
      if (activeId) {
        void api.tutorCancel(activeId).catch(() => {});
      }
    };
  }, [clearPendingDeltas]);

  const sendMessage = useCallback(
    async (input: TutorSendInput) => {
      const text = input.content.trim();
      if (
        !text ||
        activeStreamIdRef.current ||
        inFlightSendEpochRef.current === streamEpochRef.current
      ) {
        return null;
      }
      clearPendingDeltas();
      bufferedEventsRef.current.clear();
      setStreamError(null);
      setIsStreaming(true);
      const epoch = streamEpochRef.current;
      inFlightSendEpochRef.current = epoch;
      activeSessionIdRef.current = input.sessionId;

      const optimisticUserMsgId = `pending-user-${Date.now()}`;
      const optimisticAstMsgId = `pending-ast-${Date.now()}`;
      setPendingTurn({
        sessionId: input.sessionId,
        userMessageId: optimisticUserMsgId,
        assistantMessageId: optimisticAstMsgId,
        userContent: text,
        contextSnippet: input.contextSnippet ?? null,
        assistantContent: "",
        reasoning: "",
        citations: [],
        autoSelectedSkillIds: [],
        error: null,
        done: false,
      });

      try {
        const res = await api.tutorSend({ ...input, content: text });
        if (inFlightSendEpochRef.current === epoch) {
          inFlightSendEpochRef.current = null;
        }
        if (epoch !== streamEpochRef.current) {
          bufferedEventsRef.current.delete(res.streamId);
          const wasInFlightCancelled = cancelledInFlightEpochsRef.current.delete(epoch);
          if (wasInFlightCancelled && mountedRef.current) {
            cancelledStreamIdsRef.current.add(res.streamId);
            await api.tutorCancel(res.streamId).catch(() => {});
            if (!mountedRef.current) return null;
            qc.setQueryData<TutorSessionDetail>(["tutorSession", input.sessionId], (old) => {
              if (!old) return old;
              if (old.messages.some((m) => m.id === res.userMessageId)) {
                return old;
              }
              return {
                ...old,
                messages: [
                  ...old.messages,
                  {
                    id: res.userMessageId,
                    sessionId: input.sessionId,
                    role: "user",
                    content: text,
                    citations: [],
                    citationsJson: null,
                    contextSnippet: input.contextSnippet ?? null,
                    tokenIn: 0,
                    tokenOut: 0,
                    createdAt: new Date().toISOString(),
                  },
                ],
              };
            });
            setPendingTurn((prev) =>
              prev && prev.userMessageId === optimisticUserMsgId
                ? {
                    ...prev,
                    userMessageId: res.userMessageId,
                    assistantMessageId: res.assistantMessageId,
                    done: true,
                  }
                : prev,
            );
            void qc.invalidateQueries({ queryKey: ["tutorSession", input.sessionId] });
            void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
            void qc.invalidateQueries({ queryKey: ["usageSummary"] });
          } else {
            void api.tutorCancel(res.streamId).catch(() => {});
          }
          // Cancellation stops the reply, but the acknowledged user message is already persisted.
          return wasInFlightCancelled ? res : null;
        }
        activeStreamIdRef.current = res.streamId;
        setStreamId(res.streamId);
        setPendingTurn((prev) =>
          prev
            ? {
                ...prev,
                userMessageId: res.userMessageId,
                assistantMessageId: res.assistantMessageId,
              }
            : prev,
        );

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
        cancelledInFlightEpochsRef.current.delete(epoch);
        if (inFlightSendEpochRef.current === epoch) {
          inFlightSendEpochRef.current = null;
        }
        bufferedEventsRef.current.clear();
        if (epoch !== streamEpochRef.current) return null;
        clearPendingDeltas();
        const msg = errorTextRef.current(err);
        setStreamError(msg);
        setIsStreaming(false);
        setPendingTurn((prev) => (prev ? { ...prev, error: msg, done: true } : prev));
        return null;
      }
    },
    [clearPendingDeltas, processDelta, processDone, processError, qc],
  );

  return {
    streamId,
    isStreaming,
    pendingTurn,
    lastUsage,
    streamError,
    sendMessage,
    cancelStream,
    resetStream,
  };
}
