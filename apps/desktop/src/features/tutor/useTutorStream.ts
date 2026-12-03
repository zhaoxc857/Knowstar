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

const DELTA_FLUSH_MS = 50;

export interface PendingTutorTurn {
  sessionId: string;
  userMessageId: string;
  assistantMessageId: string;
  userContent: string;
  contextSnippet: string | null;
  assistantContent: string;
  reasoning: string;
  citations: ResolvedChunk[];
  error: string | null;
  done: boolean;
}

export function useTutorStream() {
  const qc = useQueryClient();
  const errorText = useErrorText();

  const [streamId, setStreamId] = useState<string | null>(null);
  const [isStreaming, setIsStreaming] = useState(false);
  const [pendingTurn, setPendingTurn] = useState<PendingTutorTurn | null>(null);
  const [lastUsage, setLastUsage] = useState<Usage | null>(null);
  const [streamError, setStreamError] = useState<string | null>(null);

  const activeStreamIdRef = useRef<string | null>(null);
  const streamEpochRef = useRef(0);
  const pendingDeltaRef = useRef("");
  const pendingReasoningRef = useRef("");
  const flushTimerRef = useRef<number | null>(null);

  const clearPendingDeltas = useCallback(() => {
    if (flushTimerRef.current !== null) {
      window.clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    pendingDeltaRef.current = "";
    pendingReasoningRef.current = "";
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
    streamEpochRef.current += 1;
    flushPendingDeltas();
    const activeId = activeStreamIdRef.current;
    activeStreamIdRef.current = null;
    setStreamId(null);
    setIsStreaming(false);
    setPendingTurn((prev) => (prev ? { ...prev, done: true } : prev));
    if (activeId) {
      try {
        await api.tutorCancel(activeId);
      } catch {
        // Ignore cancel failures for already-finished streams
      }
    }
  }, [flushPendingDeltas]);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;

    const handleDelta = (payload: LlmDeltaPayload) => {
      if (!activeStreamIdRef.current || payload.streamId !== activeStreamIdRef.current) {
        return;
      }
      if (payload.delta) {
        pendingDeltaRef.current += payload.delta;
      }
      if (payload.reasoningDelta) {
        pendingReasoningRef.current += payload.reasoningDelta;
      }
      if (payload.delta || payload.reasoningDelta) {
        scheduleFlush();
      }
    };

    const handleDone = (payload: LlmDonePayload) => {
      if (!activeStreamIdRef.current || payload.streamId !== activeStreamIdRef.current) {
        return;
      }
      flushPendingDeltas();
      activeStreamIdRef.current = null;
      setStreamId(null);
      setIsStreaming(false);
      if (payload.usage) {
        setLastUsage(payload.usage);
      }

      setPendingTurn((prev) => {
        if (!prev) return null;
        const finalContent =
          payload.content !== undefined && payload.content !== null
            ? payload.content
            : prev.assistantContent;
        const finalCitations = payload.citations ?? prev.citations;

        qc.setQueryData<TutorSessionDetail>(["tutorSession", payload.sessionId], (old) => {
          if (!old) return old;
          const nextMessages: TutorMessage[] = old.messages.map((m) =>
            m.id === payload.messageId
              ? {
                  ...m,
                  content: finalContent,
                  citations: finalCitations,
                  citationsJson: JSON.stringify(finalCitations),
                  tokenIn: payload.usage?.promptTokens ?? m.tokenIn,
                  tokenOut: payload.usage?.completionTokens ?? m.tokenOut,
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
            });
          }
          return {
            ...old,
            messages: nextMessages,
          };
        });

        return {
          ...prev,
          assistantContent: finalContent,
          citations: finalCitations,
          done: true,
        };
      });

      void qc.invalidateQueries({ queryKey: ["tutorSession", payload.sessionId] });
      void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      void qc.invalidateQueries({ queryKey: ["usageSummary"] });
      void qc.invalidateQueries({ queryKey: ["providerBalance"] });
    };

    const handleError = (payload: LlmErrorPayload) => {
      if (!activeStreamIdRef.current || payload.streamId !== activeStreamIdRef.current) {
        return;
      }
      flushPendingDeltas();
      activeStreamIdRef.current = null;
      setStreamId(null);
      setIsStreaming(false);
      const msg = errorText({ code: payload.code, message: payload.message });
      setStreamError(msg);
      setPendingTurn((prev) => (prev ? { ...prev, error: msg, done: true } : prev));
      void qc.invalidateQueries({ queryKey: ["tutorSession", payload.sessionId] });
    };

    void listenLlmEvents({
      onDelta: handleDelta,
      onDone: handleDone,
      onError: handleError,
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
  }, [errorText, flushPendingDeltas, qc, scheduleFlush]);

  useEffect(() => {
    return () => {
      streamEpochRef.current += 1;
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
      if (!text || activeStreamIdRef.current) return null;
      clearPendingDeltas();
      setStreamError(null);
      setIsStreaming(true);
      const epoch = streamEpochRef.current;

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
        error: null,
        done: false,
      });

      try {
        const res = await api.tutorSend({ ...input, content: text });
        if (epoch !== streamEpochRef.current) {
          void api.tutorCancel(res.streamId).catch(() => {});
          return null;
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
        return res;
      } catch (err) {
        if (epoch !== streamEpochRef.current) return null;
        clearPendingDeltas();
        const msg = errorText(err);
        setStreamError(msg);
        setIsStreaming(false);
        setPendingTurn((prev) => (prev ? { ...prev, error: msg, done: true } : prev));
        return null;
      }
    },
    [clearPendingDeltas, errorText],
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
