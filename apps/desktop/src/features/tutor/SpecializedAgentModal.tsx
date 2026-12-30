import { useStudyArea } from "@/features/studyCapture/areas";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  ArrowRight,
  Brain,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Compass,
  GraduationCap,
  Loader2,
  Lock,
  Quote,
  RefreshCw,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  Stethoscope,
  Unlock,
  User,
  Wrench,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useInRouterContext, useNavigate } from "react-router";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { DocExcerpt, MathInputPreview } from "@/components/DocExcerpt";
import { DocRenderer } from "@/components/DocRenderer";
import { Badge } from "@/components/ui/card";
import { useConversationScroll } from "./useConversationScroll";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/form";
import {
  agentApi,
  reduceAgentStreamState,
  subscribeAgentStream,
  type AgentSessionSnapshot,
  type AgentStreamPayload,
  type EpistemicMode,
  type LearningAgentId,
  type LiveAgentStreamState,
} from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import { api, isAppError, type ModelRef, type ResolvedChunk, type TutorMessage } from "@/lib/ipc";
import { invalidateAfterAgentTurn } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";
import { AgentMemoryModal } from "@/components/AgentMemoryModal";
import { CitationList } from "./CitationList";
import { normalizeTutorCitations, parseCitationsJson, toCitationMap } from "./citationNormalize";

export interface SpecializedAgentModalProps {
  isOpen: boolean;
  onClose: () => void;
  agentId: LearningAgentId;
  model?: ModelRef;
  resumeExisting?: boolean;
  title?: string | null;
  scopeKind?: string | null;
  scopeId?: string | null;
  questionId?: string | null;
  kpId?: string | null;
  mistakeId?: string | null;
  selectedText?: string | null;
  learnerDraft?: string | null;
  defenseMode?: boolean;
  transferContext?: string | null;
  defaultEpistemicMode?: EpistemicMode;
  onSnapshotUpdate?: (snapshot: AgentSessionSnapshot) => void;
  onStartVariantPractice?: () => void;
  onCompleted?: (snapshot: AgentSessionSnapshot) => void;
}

const HINT_TIERS = [1, 2, 3, 4] as const;
const DIAGNOSTICIAN_PHASES = [
  "elicit_reasoning",
  "diagnose_root_cause",
  "trace_prereq",
  "refutation_repair",
  "gate_with_variant",
  "conclude",
] as const;

function AgentMessageBubble({
  message,
  agentId,
  onNavigateCitation,
}: {
  message: TutorMessage;
  agentId: LearningAgentId;
  onNavigateCitation?: (resolved: ResolvedChunk) => void;
}) {
  const { t } = useTranslation();
  const isUser = message.role === "user";
  const resolvedCitations: ResolvedChunk[] = useMemo(
    () =>
      message.citations && message.citations.length > 0
        ? message.citations
        : parseCitationsJson(message.citationsJson),
    [message.citations, message.citationsJson],
  );
  const citationMap = useMemo(() => toCitationMap(resolvedCitations), [resolvedCitations]);
  const normalizedContent = useMemo(
    () => (isUser ? message.content : normalizeTutorCitations(message.content)),
    [isUser, message.content],
  );

  return (
    <div
      data-testid={`agent-msg-${message.role}`}
      className={cn("flex gap-3", isUser ? "flex-row-reverse" : "flex-row")}
    >
      <div
        className={cn(
          "mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full border",
          isUser
            ? "border-primary/30 bg-primary/10 text-primary"
            : agentId === "socratic-coach"
              ? "border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300"
              : agentId === "misconception-diagnostician"
                ? "border-rose-500/30 bg-rose-500/10 text-rose-700 dark:text-rose-300"
                : "border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
        )}
      >
        {isUser ? (
          <User className="size-3.5" />
        ) : agentId === "socratic-coach" ? (
          <Sparkles className="size-3.5" />
        ) : agentId === "misconception-diagnostician" ? (
          <Stethoscope className="size-3.5" />
        ) : (
          <GraduationCap className="size-3.5" />
        )}
      </div>

      <div
        className={cn(
          "min-w-0 max-w-[85%] rounded-xl border px-3.5 py-2.5 text-sm leading-relaxed",
          isUser
            ? "border-primary/25 bg-primary/8 text-foreground"
            : "ks-glass-surface border-[var(--ks-glass-border)] text-foreground",
        )}
      >
        <div className="mb-1 text-[11px] font-medium text-muted-foreground">
          {isUser
            ? t("agentsLearning.youLabel")
            : agentId === "socratic-coach"
              ? t("agentsLearning.socraticBadge")
              : agentId === "misconception-diagnostician"
                ? t("p2Learning.diagnosticianBadge")
                : t("agentsLearning.feynmanBadge")}
        </div>
        {isUser ? (
          <div className="whitespace-pre-wrap break-words"><DocExcerpt text={message.content} /></div>
        ) : (
          <>
            <DocRenderer
              content={normalizedContent}
              citations={citationMap}
              autoResolveCitations={false}
              onNavigateCitation={onNavigateCitation}
            />
            <CitationList citations={resolvedCitations} onNavigate={onNavigateCitation} />
          </>
        )}
      </div>
    </div>
  );
}

export function SpecializedAgentModal({
  isOpen,
  onClose,
  agentId,
  model,
  resumeExisting,
  title,
  scopeKind,
  scopeId,
  questionId,
  kpId,
  mistakeId,
  selectedText,
  learnerDraft,
  defenseMode,
  transferContext,
  defaultEpistemicMode,
  onSnapshotUpdate,
  onStartVariantPractice,
  onCompleted,
}: SpecializedAgentModalProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const inRouter = useInRouterContext();

  const [snapshot, setSnapshot] = useState<AgentSessionSnapshot | null>(null);
  const [pendingUserMessage, setPendingUserMessage] = useState<TutorMessage | null>(null);
  const [input, setInput] = useState("");
  const [isStarting, setIsStarting] = useState(false);
  const [resumed, setResumed] = useState(false);
  const freshRef = useRef(false);
  const [isSending, setIsSending] = useState(false);
  const [stopState, setStopState] = useState<"idle" | "stopping" | "stopped">("idle");
  const [liveStream, setLiveStream] = useState<LiveAgentStreamState | null>(null);
  const [thinkingOpen, setThinkingOpen] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [memoryModalOpen, setMemoryModalOpen] = useState(false);
  const resolvedDefaultEpistemic: EpistemicMode =
    defaultEpistemicMode ?? (agentId === "socratic-coach" ? "exploration" : "grounded");
  const [epistemicMode, setEpistemicMode] = useState<EpistemicMode>(resolvedDefaultEpistemic);
  const epistemicRef = useRef(epistemicMode);
  epistemicRef.current = epistemicMode;

  // A late opening from a previous modal can have the same agentId, and
  // retrying a turn can even reuse the session. Match this invocation only.
  const requestRef = useRef<{ id: string; sessionId: string | null; stopping?: boolean } | null>(null);
  const notifiedCompletedSessionRef = useRef<string | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const { viewport, syncScroll, jumpToLatest, handleScroll, jumpButton } = useConversationScroll();
  const errorTextRef = useRef(errorText);
  errorTextRef.current = errorText;
  const onCompletedRef = useRef(onCompleted);
  onCompletedRef.current = onCompleted;
  const onSnapshotUpdateRef = useRef(onSnapshotUpdate);
  onSnapshotUpdateRef.current = onSnapshotUpdate;
  const learnerDraftRef = useRef(learnerDraft);
  learnerDraftRef.current = learnerDraft;
  const transferContextRef = useRef(transferContext);
  transferContextRef.current = transferContext;
  const langRef = useRef(i18n.language);
  langRef.current = i18n.language;

  const isSocratic = agentId === "socratic-coach";
  const isFeynman = agentId === "feynman-examiner";
  const isDiagnostician = agentId === "misconception-diagnostician";
  const isTransferDefense = isFeynman && Boolean(defenseMode || snapshot?.defenseMode);

  const invalidateLearningQueries = useCallback(async () => {
    await invalidateAfterAgentTurn(qc);
  }, [qc]);

  const stopRequest = useCallback(() => {
    const request = requestRef.current;
    if (!request || request.stopping) return;
    // Keep the turn occupied until the original IPC call acknowledges the
    // stop. A tool may still be finishing an already-started write.
    request.stopping = true;
    setStopState("stopping");
    setErrorMsg(null);
    void api.tutorCancel("agent:" + request.id).catch(err => {
      if (requestRef.current !== request) return;
      request.stopping = false;
      setStopState("idle");
      setErrorMsg(errorTextRef.current(err));
    });
  }, []);

  const handleFailure = useCallback((err: unknown) => {
    if (isAppError(err) && err.code === "cancelled") {
      setStopState("stopped");
      setErrorMsg(null);
    } else {
      setStopState("idle");
      setErrorMsg(errorTextRef.current(err));
    }
  }, []);

  const handleSnapshotUpdate = useCallback(
    async (next: AgentSessionSnapshot) => {
      setSnapshot(next);
      onSnapshotUpdateRef.current?.(next);
      if (
        next.completed &&
        notifiedCompletedSessionRef.current !== next.session.id
      ) {
        notifiedCompletedSessionRef.current = next.session.id;
        await invalidateLearningQueries();
        onCompletedRef.current?.(next);
      } else if (next.toolEvents.length > 0) {
        await invalidateLearningQueries();
      }
    },
    [invalidateLearningQueries],
  );

  const modelId = model?.model;
  const providerId = model?.providerId;
  const startSession = useCallback(async (fresh = false) => {
    if (requestRef.current) return;
    jumpToLatest();
    const request = { id: crypto.randomUUID(), sessionId: null };
    requestRef.current = request;
    freshRef.current = fresh;
    setStopState("idle");
    setResumed(false);
    setIsStarting(true);
    setLiveStream(null);
    setThinkingOpen(false);
    setErrorMsg(null);
    setSnapshot(null);
    notifiedCompletedSessionRef.current = null;
    try {
      const next = await agentApi.sessionStart({
        requestId: request.id,
        agentId,
        ...(providerId && modelId ? { providerId, modelId } : {}),
        ...(resumeExisting && !fresh ? { resumeExisting: true } : {}),
        scopeKind: scopeKind ?? null,
        scopeId: scopeId ?? null,
        questionId: questionId ?? null,
        kpId: kpId ?? null,
        mistakeId: mistakeId ?? null,
        selectedText: selectedText ?? null,
        learnerDraft: learnerDraftRef.current ?? null,
        defenseMode: defenseMode || undefined,
        transferContext: transferContextRef.current?.trim() || null,
        epistemicMode: epistemicRef.current,
        outLang: langRef.current,
        generateOpening: true,
      });
      if (requestRef.current !== request) return;
      setStopState("idle");
      setErrorMsg(null);
      setResumed(!!resumeExisting && !fresh && next.turnCount > 0);
      setLiveStream(null);
      setThinkingOpen(false);
      await handleSnapshotUpdate(next);
    } catch (err) {
      if (requestRef.current !== request) return;
      setLiveStream(null);
      setThinkingOpen(false);
      handleFailure(err);
    } finally {
      if (requestRef.current === request) {
        requestRef.current = null;
        setIsStarting(false);
      }
    }
  }, [
    agentId,
    defenseMode,
    handleFailure,
    handleSnapshotUpdate,
    jumpToLatest,
    kpId,
    mistakeId,
    modelId,
    providerId,
    questionId,
    resumeExisting,
    scopeId,
    scopeKind,
    selectedText,
  ]);

  useEffect(() => {
    epistemicRef.current = resolvedDefaultEpistemic;
    setEpistemicMode(resolvedDefaultEpistemic);

    if (!isOpen) {
      requestRef.current = null;
      setStopState("idle");
      notifiedCompletedSessionRef.current = null;
      setSnapshot(null);
      setPendingUserMessage(null);
      setLiveStream(null);
      setThinkingOpen(false);
      setInput("");
      setErrorMsg(null);
      setIsStarting(false);
      setIsSending(false);
      setMemoryModalOpen(false);
      return;
    }
    setPendingUserMessage(null);
    setLiveStream(null);
    setThinkingOpen(false);
    setInput("");
    setIsSending(false);
    setMemoryModalOpen(false);
    // StrictMode replays effects before the first microtask. Only the live
    // mount should start a potentially billable opening.
    let disposed = false;
    queueMicrotask(() => {
      if (!disposed) void startSession();
    });
    return () => {
      disposed = true;
      const pending = requestRef.current;
      requestRef.current = null;
      if (pending && !pending.stopping) void api.tutorCancel("agent:" + pending.id).catch(() => {});
    };
  }, [isOpen, startSession, resolvedDefaultEpistemic]);

  useEffect(() => {
    if (!isOpen) return;
    return subscribeAgentStream((payload: AgentStreamPayload) => {
      const request = requestRef.current;
      if (!request || request.stopping || request.id !== payload.requestId || payload.agentId !== agentId) return;
      const sid = payload.sessionId?.trim();
      if (!sid || (request.sessionId && request.sessionId !== sid)) return;
      request.sessionId = sid;
      setLiveStream((prev) => reduceAgentStreamState(prev, payload));
    });
  }, [agentId, isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape" && !memoryModalOpen) {
        e.preventDefault();
        if (e.repeat) return;
        if (requestRef.current) stopRequest();
        else onClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [isOpen, memoryModalOpen, onClose, stopRequest]);

  useLayoutEffect(() => {
    if (!isOpen) return;
    const launcher = document.activeElement;
    dialogRef.current?.focus({ preventScroll: true });
    return () => {
      if (launcher instanceof HTMLElement && launcher.isConnected) launcher.focus({ preventScroll: true });
    };
  }, [isOpen]);

  useLayoutEffect(() => {
    if (!isOpen || memoryModalOpen) return;
    const active = document.activeElement;
    if (active !== document.body && active !== dialogRef.current) return;
    const target = !snapshot || isStarting || isSending ? dialogRef.current : composerRef.current;
    target?.focus({ preventScroll: true });
  }, [isOpen, isStarting, isSending, memoryModalOpen, snapshot]);

  useLayoutEffect(syncScroll, [liveStream, pendingUserMessage, snapshot, isStarting, isSending, syncScroll]);

  function keepFocusInside(e: KeyboardEvent<HTMLDivElement>) {
    if (e.key !== "Tab" || e.defaultPrevented || memoryModalOpen) return;
    const focusable = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(
      "button, input, textarea, select, a[href], summary, [tabindex='0']",
    )).filter(el => el.tabIndex >= 0 && !el.matches(":disabled") && el.checkVisibility?.() !== false);
    const first = focusable[0];
    const last = focusable.at(-1);
    if (e.target === e.currentTarget || e.target === (e.shiftKey ? first : last)) {
      e.preventDefault();
      (e.shiftKey ? last : first)?.focus();
    }
  }

  const sendMessage = useCallback(
    async (
      content: string,
      opts?: { requestReveal?: boolean; finishAudit?: boolean },
    ) => {
      if (!snapshot || isSending || isStarting || requestRef.current) return;
      const trimmed = content.trim();
      if (!trimmed) return;

      const request = { id: crypto.randomUUID(), sessionId: snapshot.session.id };
      requestRef.current = request;
      jumpToLatest();
      const isComposerTurn = !opts?.requestReveal && !opts?.finishAudit;
      setStopState("idle");
      setResumed(false);
      setIsSending(true);
      setLiveStream(null);
      setThinkingOpen(false);
      setErrorMsg(null);
      if (isComposerTurn) {
        setInput("");
      }
      setPendingUserMessage({
        id: `pending-user-${request.id}`,
        sessionId: snapshot.session.id,
        role: "user",
        content: trimmed,
        citations: [],
        citationsJson: null,
        contextSnippet: null,
        tokenIn: 0,
        tokenOut: 0,
        createdAt: new Date().toISOString(),
      });
      try {
        const next = await agentApi.sessionSend({
          requestId: request.id,
          sessionId: snapshot.session.id,
          content: trimmed,
          requestReveal: opts?.requestReveal,
          finishAudit: opts?.finishAudit,
          epistemicMode: epistemicRef.current,
          outLang: langRef.current,
        });
        if (requestRef.current !== request) {
          if (next.completed || next.toolEvents.length) void invalidateLearningQueries();
          return;
        }
        setStopState("idle");
        setErrorMsg(null);
        setPendingUserMessage(null);
        setLiveStream(null);
        setThinkingOpen(false);
        await handleSnapshotUpdate(next);
      } catch (err) {
        // A completed write can outlive the modal or the interrupted answer.
        void invalidateLearningQueries();
        if (requestRef.current !== request) return;
        setPendingUserMessage(null);
        setLiveStream(null);
        setThinkingOpen(false);
        if (isComposerTurn) {
          setInput((prev) => prev || trimmed);
        }
        handleFailure(err);
      } finally {
        if (requestRef.current === request) {
          requestRef.current = null;
          setIsSending(false);
        }
      }
    },
    [handleFailure, handleSnapshotUpdate, invalidateLearningQueries, isSending, isStarting, jumpToLatest, snapshot],
  );

  const handleComposerKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (
      e.key === "Enter" &&
      !e.shiftKey &&
      !e.nativeEvent.isComposing &&
      e.keyCode !== 229
    ) {
      e.preventDefault();
      void sendMessage(input);
    }
  };

  const studyArea = useStudyArea(isOpen && snapshot && !isStarting && !isSending && !memoryModalOpen
    ? { kind: "tutor", entityId: snapshot.session.id } : null);
  if (!isOpen) return null;

  const baseVisibleMessages = (snapshot?.messages ?? []).filter(
    (m) => m.role === "user" || m.role === "assistant",
  );
  const visibleMessages =
    pendingUserMessage &&
    snapshot &&
    pendingUserMessage.sessionId === snapshot.session.id
      ? [...baseVisibleMessages, pendingUserMessage]
      : baseVisibleMessages;
  const displayTitle =
    title?.trim() ||
    snapshot?.session.title ||
    (isSocratic
      ? t("agentsLearning.socraticBadge")
      : isDiagnostician
        ? t("p2Learning.diagnosticianBadge")
        : t("agentsLearning.feynmanBadge"));
  const currentDiagPhaseIdx = isDiagnostician
    ? DIAGNOSTICIAN_PHASES.indexOf(
        (snapshot?.phase ?? "elicit_reasoning") as (typeof DIAGNOSTICIAN_PHASES)[number],
      )
    : -1;
  const hasVariantGateBlockedEvent = Boolean(
    snapshot?.toolEvents.some(
      (ev) => ev.toolName === "resolve_mistake_guarded" && ev.isError,
    ),
  );

  return (
    <div
      data-testid="specialized-agent-modal-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-3 sm:p-6"
      onClick={(e) => {
        if (e.target === e.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        data-study-area={studyArea}
        ref={dialogRef}
        tabIndex={-1}
        onKeyDown={keepFocusInside}
        aria-modal="true"
        aria-label={displayTitle}
        data-testid="specialized-agent-modal"
        className="ks-glass-dense flex h-[min(86vh,760px)] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-[var(--ks-glass-border)] outline-none"
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b border-border/60 px-5 py-4">
          <div className="min-w-0 flex-1 space-y-1.5">
            <div className="flex flex-wrap items-center gap-2">
              <Badge
                data-testid="agent-persona-badge"
                className={
                  isSocratic
                    ? "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300"
                    : isDiagnostician
                      ? "border-rose-500/40 bg-rose-500/10 text-rose-800 dark:text-rose-300"
                      : "border-emerald-500/40 bg-emerald-500/10 text-emerald-800 dark:text-emerald-300"
                }
              >
                {isSocratic ? (
                  <Sparkles className="mr-1 size-3" />
                ) : isDiagnostician ? (
                  <Stethoscope className="mr-1 size-3" />
                ) : (
                  <Brain className="mr-1 size-3" />
                )}
                {isSocratic
                  ? t("agentsLearning.socraticBadge")
                  : isDiagnostician
                    ? t("p2Learning.diagnosticianBadge")
                    : t("agentsLearning.feynmanBadge")}
              </Badge>

              {isTransferDefense && (
                <Badge
                  data-testid="feynman-defense-mode-badge"
                  className="border-indigo-500/40 bg-indigo-500/10 text-indigo-800 dark:text-indigo-300"
                >
                  <ShieldCheck className="mr-1 size-3" />
                  {t("p2Learning.transferDefenseBadge")}
                </Badge>
              )}

              {snapshot && (
                <Badge data-testid="agent-phase-pill" className="bg-muted text-foreground">
                  {snapshot.phaseTitle}
                </Badge>
              )}

              {(snapshot?.session.modelId || modelId) && (
                <span className="max-w-44 truncate text-xs text-muted-foreground"
                  title={snapshot?.session.modelId || modelId}>
                  {snapshot?.session.modelId || modelId}
                </span>
              )}

              {isSocratic && snapshot && (
                <Badge
                  data-testid="agent-spoiler-status"
                  className={
                    snapshot.revealUnlocked
                      ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                      : "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300"
                  }
                >
                  {snapshot.revealUnlocked ? (
                    <Unlock className="mr-1 size-3" />
                  ) : (
                    <ShieldCheck className="mr-1 size-3" />
                  )}
                  {snapshot.revealUnlocked
                    ? t("agentsLearning.revealUnlockedTag")
                    : t("agentsLearning.antiSpoilerTag")}
                </Badge>
              )}

              {snapshot && snapshot.turnCount > 0 && (
                <span className="text-xs text-muted-foreground">
                  {t("agentsLearning.turnCount", { count: snapshot.turnCount })}
                </span>
              )}
            </div>

            <h2 className="truncate text-base font-semibold text-foreground">{displayTitle}</h2>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <div
              data-testid="epistemic-mode-switcher"
              title={
                epistemicMode === "exploration"
                  ? t("epistemic.explorationDesc")
                  : t("epistemic.groundedDesc")
              }
              className="ks-glass-surface inline-flex items-center rounded-xl border border-[var(--ks-glass-border)] p-0.5 text-[11px]"
            >
              <button
                type="button"
                data-testid="epistemic-mode-exploration"
                aria-pressed={epistemicMode === "exploration"}
                onClick={() => {
                  setEpistemicMode("exploration");
                }}
                className={cn(
                  "inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition-colors",
                  epistemicMode === "exploration"
                    ? "ks-glass-pill bg-amber-500/15 text-amber-800 dark:text-amber-300"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <Compass className="size-3" />
                <span>{t("epistemic.explorationShort")}</span>
              </button>
              <button
                type="button"
                data-testid="epistemic-mode-grounded"
                aria-pressed={epistemicMode === "grounded"}
                onClick={() => {
                  setEpistemicMode("grounded");
                }}
                className={cn(
                  "inline-flex items-center gap-1 rounded-lg px-2 py-1 font-medium transition-colors",
                  epistemicMode === "grounded"
                    ? "ks-glass-pill bg-emerald-500/15 text-emerald-800 dark:text-emerald-300"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <ShieldCheck className="size-3" />
                <span>{t("epistemic.groundedShort")}</span>
              </button>
            </div>

            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="agent-memory-trigger-btn"
              aria-label={t("agentMemory.triggerBtn")}
              onClick={() => setMemoryModalOpen(true)}
            >
              <Brain className="size-3.5 text-primary" />
              <span className="hidden sm:inline">{t("agentMemory.triggerBtn")}</span>
            </Button>

            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("agentsLearning.close")}
              data-testid="agent-modal-close"
              onClick={onClose}
            >
              <X className="size-4" />
            </Button>
          </div>
        </div>

        {/* Socratic 4-Tier Hint Ladder Bar */}
        {isSocratic && snapshot && (
          <div
            data-testid="socratic-hint-ladder"
            className="flex flex-wrap items-center justify-between gap-3 border-b border-border bg-muted/30 px-5 py-2.5 text-xs"
          >
            <div className="flex flex-1 flex-wrap items-center gap-2">
              <span className="font-medium text-muted-foreground">
                {t("agentsLearning.hintLadderLabel")}:
              </span>
              <div className="flex items-center gap-1.5">
                {HINT_TIERS.map((tier) => {
                  const active = snapshot.hintLevel >= tier;
                  return (
                    <div
                      key={tier}
                      data-testid={`hint-tier-step-${tier}`}
                      data-active={active ? "true" : "false"}
                      className={cn(
                        "flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                        active
                          ? "border-amber-500/50 bg-amber-500/15 text-amber-800 dark:text-amber-200"
                          : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground",
                      )}
                    >
                      <span>L{tier}</span>
                      <span className="hidden sm:inline">
                        {t(`agentsLearning.hintTierNames.${tier}`)}
                      </span>
                    </div>
                  );
                })}
              </div>
              <span className="text-[11px] text-muted-foreground">
                {t("agentsLearning.hintTierProgress", {
                  current: snapshot.hintLevel,
                  max: snapshot.maxHintLevel || 4,
                })}
              </span>
            </div>

            {!snapshot.revealUnlocked && !snapshot.completed && (
              <Button
                type="button"
                size="sm"
                variant={snapshot.canUnlockReveal ? "default" : "outline"}
                data-testid="socratic-unlock-reveal-btn"
                disabled={!snapshot.canUnlockReveal || isSending}
                title={
                  snapshot.canUnlockReveal
                    ? t("agentsLearning.unlockRevealBtn")
                    : t("agentsLearning.unlockRevealHint")
                }
                onClick={() =>
                  void sendMessage(t("agentsLearning.unlockRevealPrompt"), {
                    requestReveal: true,
                  })
                }
              >
                {snapshot.canUnlockReveal ? (
                  <Unlock className="size-3.5" />
                ) : (
                  <Lock className="size-3.5" />
                )}
                {t("agentsLearning.unlockRevealBtn")}
              </Button>
            )}
          </div>
        )}

        {/* Feynman Action Bar */}
        {isFeynman && snapshot && !snapshot.completed && (
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/30 px-5 py-2 text-xs">
            <span className="text-muted-foreground">
              {snapshot.turnCount > 0
                ? t("agentsLearning.auditContinue")
                : isTransferDefense
                  ? t("agentsLearning.auditTransfer")
                  : t("agentsLearning.auditStart")}
            </span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="feynman-finish-audit-btn"
              disabled={snapshot.turnCount < 1 || isSending}
              onClick={() =>
                void sendMessage(t("agentsLearning.finishAuditPrompt"), {
                  finishAudit: true,
                })
              }
            >
              <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
              {t("agentsLearning.finishAuditBtn")}
            </Button>
          </div>
        )}

        {/* Misconception Diagnostician Clinical Refutation Phase Bar & Variant Gate */}
        {isDiagnostician && snapshot && (
          <div
            data-testid="diagnostician-phase-bar"
            className="space-y-2 border-b border-border bg-muted/30 px-5 py-2.5 text-xs"
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-1 flex-wrap items-center gap-1.5">
                <span className="font-medium text-muted-foreground">
                  {t("p2Learning.clinicalPhaseLabel")}:
                </span>
                {DIAGNOSTICIAN_PHASES.map((phaseKey, idx) => {
                  const isCurrent = snapshot.phase === phaseKey;
                  const isDone =
                    snapshot.completed ||
                    (currentDiagPhaseIdx >= 0 && idx < currentDiagPhaseIdx);
                  return (
                    <div
                      key={phaseKey}
                      data-testid={`diagnostician-phase-step-${phaseKey}`}
                      data-active={isCurrent ? "true" : "false"}
                      data-done={isDone ? "true" : "false"}
                      className={cn(
                        "flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                        isCurrent
                          ? "border-rose-500/50 bg-rose-500/15 text-rose-800 dark:text-rose-200"
                          : isDone
                            ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                            : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground",
                      )}
                    >
                      <span>{idx + 1}.</span>
                      <span>{t(`p2Learning.phases.${phaseKey}`)}</span>
                    </div>
                  );
                })}
              </div>

              {!snapshot.mistakeResolved && !snapshot.completed && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid="diagnostician-check-gate-btn"
                  disabled={snapshot.turnCount < 1 || isSending}
                  onClick={() =>
                    void sendMessage(t("p2Learning.checkVariantGatePrompt"), {
                      finishAudit: true,
                    })
                  }
                >
                  <ShieldCheck className="size-3.5 text-rose-600 dark:text-rose-400" />
                  {t("p2Learning.checkVariantGateBtn")}
                </Button>
              )}
            </div>

            {/* Flawed Rule -> Invariant Rule Clinical Repair Card */}
            {(snapshot.flawedRule?.trim() || snapshot.invariantRule?.trim()) && (
              <div
                data-testid="diagnostician-rule-repair-card"
                className="ks-glass-surface grid gap-2 rounded-xl border border-[var(--ks-glass-border)] p-2.5 sm:grid-cols-[1fr_auto_1fr] sm:items-center"
              >
                <div className="space-y-0.5 rounded-md border border-rose-500/30 bg-rose-500/5 px-2.5 py-1.5">
                  <div className="text-[10px] font-semibold uppercase tracking-wide text-rose-700 dark:text-rose-300">
                    {t("p2Learning.flawedRuleLabel")}
                  </div>
                  <div className="text-xs text-foreground line-through decoration-rose-500/60">
                    {snapshot.flawedRule?.trim() || "—"}
                  </div>
                </div>
                <ArrowRight className="mx-auto hidden size-4 text-muted-foreground sm:block" />
                <div className="space-y-0.5 rounded-md border border-emerald-500/30 bg-emerald-500/5 px-2.5 py-1.5">
                  <div className="text-[10px] font-semibold uppercase tracking-wide text-emerald-700 dark:text-emerald-300">
                    {t("p2Learning.invariantRuleLabel")}
                  </div>
                  <div className="text-xs font-medium text-foreground">
                    {snapshot.invariantRule?.trim() || "—"}
                  </div>
                </div>
              </div>
            )}

            {/* Deterministic Variant-Pass Resolution Gate Guidance */}
            {(snapshot.mistakeResolved ||
              snapshot.phase === "gate_with_variant" ||
              hasVariantGateBlockedEvent) && (
              <div
                data-testid="diagnostician-variant-gate"
                data-verified={snapshot.mistakeResolved ? "true" : "false"}
                className={cn(
                  "flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2 text-xs",
                  snapshot.mistakeResolved
                    ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200"
                    : "border-amber-500/40 bg-amber-500/10 text-amber-900 dark:text-amber-200",
                )}
              >
                <div className="flex items-start gap-2">
                  {snapshot.mistakeResolved ? (
                    <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <ShieldAlert className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
                  )}
                  <div>
                    <div className="font-semibold">
                      {snapshot.mistakeResolved
                        ? t("p2Learning.variantGateVerifiedTitle")
                        : t("p2Learning.variantGateLockedTitle")}
                    </div>
                    <div className="opacity-90">
                      {snapshot.mistakeResolved && snapshot.verifiedByAttemptId
                        ? t("p2Learning.variantGateVerifiedDesc", {
                            attemptId: snapshot.verifiedByAttemptId,
                          })
                        : t("p2Learning.variantGateLockedDesc")}
                    </div>
                  </div>
                </div>
                {!snapshot.mistakeResolved && onStartVariantPractice && (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="diagnostician-practice-variant-btn"
                    onClick={onStartVariantPractice}
                  >
                    {t("p2Learning.practiceVariantNowBtn")}
                  </Button>
                )}
              </div>
            )}
          </div>
        )}

        {/* Optional Selected Excerpt / Learner Draft / Transfer Defense Context Banner */}
        {(selectedText?.trim() ||
          learnerDraft?.trim() ||
          (isTransferDefense && transferContext?.trim())) && (
          <div className="space-y-1.5 border-b border-border bg-muted/20 px-5 py-2.5 text-xs">
            {selectedText?.trim() && (
              <div className="flex items-start gap-2 text-muted-foreground">
                <Quote className="mt-0.5 size-3.5 shrink-0 text-primary" />
                <div className="min-w-0 flex-1">
                  <span className="mr-1.5 font-medium text-foreground">
                    {t("agentsLearning.contextExcerpt")}:
                  </span>
                  <span className="line-clamp-2">{selectedText.trim()}</span>
                </div>
              </div>
            )}
            {learnerDraft?.trim() && (
              <div className="flex items-start gap-2 text-muted-foreground">
                <User className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
                <div className="min-w-0 flex-1">
                  <span className="mr-1.5 font-medium text-foreground">
                    {t("agentsLearning.learnerDraftLabel")}:
                  </span>
                  <span className="line-clamp-2">{learnerDraft.trim()}</span>
                </div>
              </div>
            )}
            {isTransferDefense && transferContext?.trim() && (
              <div
                data-testid="feynman-transfer-context-banner"
                className="flex items-start gap-2 text-muted-foreground"
              >
                <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-indigo-600 dark:text-indigo-400" />
                <div className="min-w-0 flex-1">
                  <span className="mr-1.5 font-medium text-foreground">
                    {t("p2Learning.transferDefenseBadge")}:
                  </span>
                  <span className="line-clamp-2">{transferContext.trim()}</span>
                </div>
              </div>
            )}
          </div>
        )}

        {/* Conversation Body */}
        <div
          ref={viewport}
          data-testid="agent-modal-history"
          className="flex-1 space-y-4 overflow-y-auto overscroll-contain px-5 py-4"
          onScroll={handleScroll}
        >
          {resumed && snapshot && !isStarting && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted px-3 py-1.5 text-xs text-muted-foreground">
              {t("agentsLearning.resumed")}
              <Button type="button" size="sm" variant="ghost" data-testid="agent-fresh-start"
                onClick={() => void startSession(true)}>
                <RefreshCw className="size-3.5" />
                {t("agentsLearning.freshStart")}
              </Button>
            </div>
          )}
          {isStarting && !liveStream && (
            <div
              data-testid="agent-modal-loading"
              className="flex items-center justify-center gap-2 py-12 text-sm text-muted-foreground"
            >
              <Loader2 className="size-4 animate-spin text-primary" />
              <span>{t("agentsLearning.starting")}</span>
            </div>
          )}

          {errorMsg && !snapshot && (
            <div
              role="alert"
              data-testid="agent-modal-error"
              className="space-y-3 rounded-xl border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
            >
              <div className="flex items-start gap-2">
                <AlertCircle className="mt-0.5 size-4 shrink-0" />
                <span>{errorMsg}</span>
              </div>
              {!isStarting && <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => void startSession(freshRef.current)}
              >
                <RefreshCw className="size-3.5" />
                {t("agentsLearning.retryStart")}
              </Button>}
            </div>
          )}

          <AgentMessagesList
            messages={visibleMessages}
            agentId={agentId}
            inRouter={inRouter}
            onClose={onClose}
          />

          {(isStarting || isSending) && liveStream && (
            <div data-testid="agent-live-stream" className="flex flex-row gap-3">
              <div
                className={cn(
                  "mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full border",
                  isSocratic
                    ? "border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300"
                    : isDiagnostician
                      ? "border-rose-500/30 bg-rose-500/10 text-rose-700 dark:text-rose-300"
                      : "border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
                )}
              >
                {isSocratic ? (
                  <Sparkles className="size-3.5" />
                ) : isDiagnostician ? (
                  <Stethoscope className="size-3.5" />
                ) : (
                  <GraduationCap className="size-3.5" />
                )}
              </div>

              <div className="ks-glass-surface min-w-0 max-w-[85%] flex-1 space-y-2 rounded-xl border border-primary/25 px-3.5 py-2.5 text-sm leading-relaxed text-foreground">
                <div className="flex flex-wrap items-center gap-2 text-[11px] font-medium text-muted-foreground">
                  <span>
                    {isSocratic
                      ? t("agentsLearning.socraticBadge")
                      : isDiagnostician
                        ? t("p2Learning.diagnosticianBadge")
                        : t("agentsLearning.feynmanBadge")}
                  </span>
                  <span className="inline-flex items-center gap-1 text-primary">
                    <Loader2 className="size-3 animate-spin" />
                    {t("agentStream.streamingLabel")}
                  </span>
                  {liveStream.turn > 0 && (
                    <Badge className="bg-muted text-[10px] text-muted-foreground">
                      {t("agentStream.turnBadge", { turn: liveStream.turn })}
                    </Badge>
                  )}
                </div>

                {liveStream.reasoning.trim().length > 0 && (
                  <div className="rounded-lg border border-border/60 bg-muted/40 px-2.5 py-1.5 text-xs">
                    <button
                      type="button"
                      data-testid="agent-live-thinking-toggle"
                      aria-expanded={thinkingOpen}
                      onClick={() => setThinkingOpen((prev) => !prev)}
                      className="flex w-full items-center justify-between gap-2 text-left font-medium text-muted-foreground hover:text-foreground"
                    >
                      <span className="inline-flex items-center gap-1.5">
                        {thinkingOpen ? (
                          <ChevronDown className="size-3.5 shrink-0" />
                        ) : (
                          <ChevronRight className="size-3.5 shrink-0" />
                        )}
                        <Brain className="size-3.5 shrink-0 text-primary" />
                        <span>{t("agentStream.thinkingTitle")}</span>
                      </span>
                      <span className="text-[11px] opacity-80">
                        {thinkingOpen
                          ? t("agentStream.thinkingCollapse")
                          : t("agentStream.thinkingExpand")}
                      </span>
                    </button>
                    {thinkingOpen && (
                      <div
                        data-testid="agent-live-thinking-content"
                        className="mt-1.5 max-h-48 overflow-y-auto whitespace-pre-wrap break-words border-t border-border/50 pt-1.5 text-muted-foreground"
                      >
                        {liveStream.reasoning}
                      </div>
                    )}
                  </div>
                )}

                {liveStream.tools.length > 0 && (
                  <div
                    data-testid="agent-live-tools"
                    className="flex flex-wrap items-center gap-1.5 rounded-lg border border-border/60 bg-muted/30 px-2.5 py-1.5 text-xs"
                  >
                    <span className="inline-flex items-center gap-1 font-medium text-muted-foreground">
                      <Wrench className="size-3" />
                      {t("agentStream.liveToolsLabel")}:
                    </span>
                    {liveStream.tools.map((tool) => (
                      <Badge
                        key={tool.callId}
                        data-testid={`agent-live-tool-${tool.callId}`}
                        data-status={tool.status}
                        title={tool.toolName}
                        className={cn(
                          "text-[11px]",
                          tool.status === "running"
                            ? "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300"
                            : tool.status === "done"
                              ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                              : "border-destructive/40 bg-destructive/10 text-destructive",
                        )}
                      >
                        {tool.status === "running" ? (
                          <Loader2 className="mr-1 size-3 animate-spin" />
                        ) : tool.status === "done" ? (
                          <CheckCircle2 className="mr-1 size-3" />
                        ) : (
                          <AlertCircle className="mr-1 size-3" />
                        )}
                        {tool.status === "running"
                          ? t("agentStream.tools." + tool.toolName, { defaultValue: t("agentStream.toolRunning") })
                          : tool.outputPreview?.trim() || tool.toolName}
                      </Badge>
                    ))}
                  </div>
                )}

                {liveStream.text.length > 0 ? (
                  <div data-testid="agent-live-text">
                    <DocRenderer
                      content={normalizeTutorCitations(liveStream.text)}
                      autoResolveCitations={false}
                    />
                  </div>
                ) : (
                  <div className="text-xs text-muted-foreground">
                    {t("agentStream.waitingForTokens")}
                  </div>
                )}
              </div>
            </div>
          )}

          {isSending && (
            <div
              data-testid="agent-modal-sending"
              className="flex items-center gap-2 text-xs text-muted-foreground"
            >
              <Loader2 className="size-3.5 animate-spin text-primary" />
              <span>{t("agentsLearning.sending")}</span>
            </div>
          )}

          {/* Compact Tool Action Pills */}
          {snapshot && snapshot.toolEvents.length > 0 && (
            <div
              data-testid="agent-tool-events"
              className="flex flex-wrap items-center gap-1.5 rounded-lg border border-border/70 bg-muted/30 px-3 py-2 text-xs"
            >
              <span className="inline-flex items-center gap-1 font-medium text-muted-foreground">
                <Wrench className="size-3" />
                {t("agentsLearning.toolActionsLabel")}:
              </span>
              {snapshot.toolEvents.map((ev, idx) => (
                <Badge
                  key={`${ev.toolName}-${idx}`}
                  data-testid={`agent-tool-pill-${ev.toolName}`}
                  className={
                    ev.isError
                      ? "border-destructive/40 bg-destructive/10 text-destructive"
                      : "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                  }
                >
                  {ev.isError ? (
                    <AlertCircle className="mr-1 size-3" />
                  ) : (
                    <CheckCircle2 className="mr-1 size-3" />
                  )}
                  {ev.summary}
                </Badge>
              ))}
            </div>
          )}

          {/* Completion Debrief Banner */}
          {snapshot?.completed && (
            <div
              data-testid="agent-completed-banner"
              className="rounded-xl border border-emerald-500/40 bg-emerald-500/10 p-3.5 text-sm text-emerald-900 dark:text-emerald-200"
            >
              <div className="flex items-center gap-2 font-semibold">
                <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                <span>{t("agentsLearning.completedBannerTitle")}</span>
              </div>
              <p className="mt-1 text-xs opacity-90">
                {snapshot.summary || t("agentsLearning.completedBannerDesc")}
              </p>
            </div>
          )}

          {stopState === "stopped" && (
            <div role="status" data-testid="agent-modal-stopped"
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted px-3 py-2 text-xs text-muted-foreground">
              {t("agentsLearning.stopped")}
              {!snapshot && (
                <Button type="button" size="sm" variant="outline" data-testid="agent-modal-retry"
                  onClick={() => void startSession(freshRef.current)}>
                  <RefreshCw className="size-3.5" />
                  {t("agentsLearning.retryStart")}
                </Button>
              )}
            </div>
          )}

          {errorMsg && snapshot && (
            <div
              role="alert"
              data-testid="agent-modal-send-error"
              className="flex items-start gap-2 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              <AlertCircle className="mt-0.5 size-3.5 shrink-0" />
              <span>{errorMsg}</span>
            </div>
          )}

        </div>

        {/* Composer */}
        <div className="ks-glass-surface relative border-t border-border/60 px-5 py-3">
          {jumpButton}
          <MathInputPreview text={input} />
          <div className="flex items-end gap-2">
            <Textarea
              ref={composerRef}
              rows={2}
              value={input}
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={handleComposerKeyDown}
              disabled={!snapshot || isStarting || isSending}
              data-testid="agent-modal-input"
              placeholder={
                isSocratic
                  ? t("agentsLearning.inputPlaceholderSocratic")
                  : isDiagnostician
                    ? t("p2Learning.inputPlaceholderDiagnostician")
                    : isTransferDefense
                      ? t("p2Learning.inputPlaceholderDefense")
                      : t("agentsLearning.inputPlaceholderFeynman")
              }
              className="min-h-12 flex-1 resize-none text-sm"
            />
            {isStarting || isSending ? (
              <Button type="button" variant="outline" data-testid="agent-modal-stop"
                disabled={stopState === "stopping"} onClick={stopRequest} aria-keyshortcuts="Escape">
                {stopState === "stopping" ? <Loader2 className="size-4 animate-spin" /> : <Square className="size-3.5" />}
                {t(stopState === "stopping" ? "agentsLearning.stopping" : "common.stop")}
              </Button>
            ) : (
              <Button
                type="button"
                data-testid="agent-modal-send-btn"
                disabled={!snapshot || !input.trim()}
                onClick={() => void sendMessage(input)}
              >
                <Send className="size-4" />
                {t("agentsLearning.send")}
              </Button>
            )}
          </div>
        </div>

        <AgentMemoryModal
          isOpen={memoryModalOpen}
          onClose={() => setMemoryModalOpen(false)}
          defaultScopeKind={scopeKind === "course" ? "course" : "global"}
          defaultScopeId={scopeId ?? null}
          scopeTitle={displayTitle}
        />
      </div>
    </div>
  );
}

function AgentMessagesWithRouter({
  messages,
  agentId,
  onClose,
}: {
  messages: TutorMessage[];
  agentId: LearningAgentId;
  onClose: () => void;
}) {
  const navigate = useNavigate();
  const handleNavigate = useCallback(
    (resolved: ResolvedChunk) => {
      onClose();
      navigate(buildCitationReaderUrl(resolved));
    },
    [navigate, onClose],
  );
  return (
    <>
      {messages.map((msg) => (
        <AgentMessageBubble
          key={msg.id}
          message={msg}
          agentId={agentId}
          onNavigateCitation={handleNavigate}
        />
      ))}
    </>
  );
}

function AgentMessagesList({
  messages,
  agentId,
  inRouter,
  onClose,
}: {
  messages: TutorMessage[];
  agentId: LearningAgentId;
  inRouter: boolean;
  onClose: () => void;
}) {
  if (inRouter) {
    return <AgentMessagesWithRouter messages={messages} agentId={agentId} onClose={onClose} />;
  }
  return (
    <>
      {messages.map((msg) => (
        <AgentMessageBubble
          key={msg.id}
          message={msg}
          agentId={agentId}
          onNavigateCitation={() => onClose()}
        />
      ))}
    </>
  );
}
