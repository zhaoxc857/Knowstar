import { useStudyArea } from "@/features/studyCapture/areas";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useStore } from "zustand";
import { useConversationScroll } from "./useConversationScroll";
import { dropTutorDraft, tutorDraft } from "./tutorDrafts";
import { ChatGptUsage } from "@/components/ChatGptUsage";
import { ArrowUpRight, CheckCircle2, ExternalLink, LoaderCircle, NotebookPen, Quote, Sparkles, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { DocExcerpt, DocRenderer } from "@/components/DocRenderer";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { TutorModelPicker } from "./TutorModelPicker";
import { TutorComposer, type TutorSkills } from "./TutorComposer";
import type { LearningAgentId } from "@/lib/agentIpc";
import { studyPrefix } from "./tutorCommands";
import { useSkillNames } from "@/features/skills/useSkillCatalog";
import { enqueueFollowUp, TutorFollowUps, type FollowUps } from "./TutorFollowUps";
import { useErrorText } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { api, type ArtifactDetail, type ModelRef, type ResolvedChunk, type TutorMessage } from "@/lib/ipc";
import { invalidateAfterArtifactMutation } from "@/lib/learningCacheSync";
import { CitationList } from "./CitationList";
import { normalizeTutorCitations, parseCitationsJson, toCitationMap } from "./citationNormalize";
import { notifyTutorHistoryChange, type PendingTutorTurn } from "./useTutorStream";
import { TutorMessageActions, TutorQuestionEditor, type RequestAction, type TurnAction } from "./TutorMessageActions";
import "./tutorChat.css";

export interface DisplayTutorTurn {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  contextSnippet?: string | null;
  targetPage?: number | null;
  finishReason?: TutorMessage["finishReason"];
  reasoning?: string | null;
  progress?: PendingTutorTurn["progress"];
  contextTrimmed?: boolean;
  citations: ResolvedChunk[];
  autoSelectedSkillIds?: string[];
  error?: string | null;
  isStreaming?: boolean;
}

export type TutorResendContext = {
  contextSnippet: string | null;
  replaceFromMessageId?: string;
  expectedLastMessageId?: string;
};

type HistoryAction = {
  kind: TurnAction;
  question: DisplayTutorTurn;
  text: string;
  expectedLastMessageId?: string;
  replacesDraft: boolean;
  affectsHistory: boolean;
};

export interface QuickPromptItem {
  label: string;
  prompt: string;
  targetPage?: number;
}

export interface TutorChatPaneProps {
  sessionId: string | null;
  draftCourseId?: string | null;
  draftMaterialId?: string | null;
  messages: TutorMessage[];
  pendingTurn: PendingTutorTurn | null;
  isStreaming: boolean;
  hasModel: boolean;
  modelLabel?: string | null;
  modelProviderId?: string;
  modelPinned?: boolean;
  onModelChange?: (ref: ModelRef | null) => void;
  onCoach?: (id: LearningAgentId) => void;
  placeholder?: string;
  emptyTitle?: string;
  emptyDesc?: string;
  quickPrompts?: QuickPromptItem[];
  smartSkillMode?: boolean;
  onSmartSkillModeChange?: (enabled: boolean) => void;
  newDraftKey?: string;
  onStartDraft?: () => void;
  draftPrompt?: string;
  onDraftPromptConsumed?: (keepDraft?: boolean) => void;
  onBeforeNavigateArtifact?: () => void;
  onSend: (text: string, targetPage?: number, resend?: TutorResendContext) => Promise<boolean | void>;
  followUps?: FollowUps;
  streamError?: string | null;
  onReset?: () => void;
  onCancel: () => void | Promise<void>;
  onNavigateCitation?: (resolved: ResolvedChunk) => void;
  onBeforeNavigateSettings?: () => void;
  headerExtra?: ReactNode;
  skills?: TutorSkills;
  className?: string;
}

function mergeDisplayTurns(
  messages: TutorMessage[],
  pendingTurn: PendingTutorTurn | null,
  sessionId: string | null,
): DisplayTutorTurn[] {
  const activePending = pendingTurn?.sessionId === sessionId ? pendingTurn : null;
  const finishReason = activePending?.error ? "failed" : activePending?.stopped ? "stopped" : null;

  const base: DisplayTutorTurn[] = [];
  let matchedPendingUser = false;
  let matchedPendingAst = false;

  for (const m of messages) {
    if (m.role === "system") continue;
    const msgCitations =
      m.citations && m.citations.length > 0 ? m.citations : parseCitationsJson(m.citationsJson);

    const pendingQuestion = activePending && m.id === activePending.userMessageId;
    if (pendingQuestion) {
      matchedPendingUser = true;
    }

    if (activePending && m.id === activePending.assistantMessageId) {
      matchedPendingAst = true;
      const usePendingContent =
        !activePending.done ||
        (!m.content && (Boolean(activePending.assistantContent) || Boolean(activePending.error)));
      const content = usePendingContent ? activePending.assistantContent : m.content;
      if (activePending.done && !content.trim() && !activePending.error) {
        continue;
      }
      const citations =
        usePendingContent && activePending.citations.length > 0
          ? activePending.citations
          : msgCitations;
      const autoSelectedSkillIds =
        activePending.autoSelectedSkillIds && activePending.autoSelectedSkillIds.length > 0
          ? activePending.autoSelectedSkillIds
          : m.autoSelectedSkillIds;
      base.push({
        id: m.id,
        role: m.role,
        content,
        contextSnippet: m.contextSnippet,
        reasoning: activePending.reasoning || null,
        progress: activePending.progress,
        contextTrimmed: activePending.contextTrimmed,
        citations,
        autoSelectedSkillIds,
        error: activePending.error,
        isStreaming: !activePending.done,
      });
      continue;
    }

    // Skip empty leftover assistant placeholders when not actively streaming
    if (m.role === "assistant" && !m.content.trim()) {
      continue;
    }

    base.push({
      id: m.id,
      role: m.role,
      content: m.content,
      contextSnippet: m.contextSnippet,
      targetPage: m.targetPage ?? (pendingQuestion ? activePending.targetPage : null),
      finishReason: m.finishReason ?? (pendingQuestion ? finishReason : null),
      citations: msgCitations,
      autoSelectedSkillIds: m.autoSelectedSkillIds,
    });
  }

  if (activePending && !matchedPendingUser) {
    base.push({
      id: activePending.userMessageId,
      role: "user",
      content: activePending.userContent,
      contextSnippet: activePending.contextSnippet,
      targetPage: activePending.targetPage,
      finishReason,
      citations: [],
    });
  }
  if (
    activePending &&
    !matchedPendingAst &&
    (!activePending.done ||
      Boolean(activePending.assistantContent.trim()) ||
      Boolean(activePending.error))
  ) {
    base.push({
      id: activePending.assistantMessageId,
      role: "assistant",
      content: activePending.assistantContent,
      reasoning: activePending.reasoning || null,
      progress: activePending.progress,
      contextTrimmed: activePending.contextTrimmed,
      citations: activePending.citations,
      autoSelectedSkillIds: activePending.autoSelectedSkillIds,
      error: activePending.error,
      isStreaming: !activePending.done,
    });
  }

  return base;
}

const TutorTurnRow = memo(function TutorTurnRow({
  turn,
  skillNames,
  sessionId,
  question,
  request,
  editing,
  onEdit,
  busy,
  canSend,
  onCopyError,
  canSaveTurn,
  isSavingTurn,
  onSaveTurnNote,
  onNavigateCitation,
}: {
  turn: DisplayTutorTurn;
  skillNames: ReadonlyMap<string, string>;
  sessionId: string | null;
  question?: DisplayTutorTurn;
  request: RequestAction;
  editing: boolean;
  onEdit: (messageId: string | null) => void;
  busy: boolean;
  canSend: boolean;
  onCopyError: () => void;
  canSaveTurn: boolean;
  isSavingTurn: boolean;
  onSaveTurnNote?: (messageId: string) => void;
  onNavigateCitation?: (resolved: ResolvedChunk) => void;
}) {
  const { t } = useTranslation();
  const normalizedContent = useMemo(
    () => (turn.role === "assistant" ? normalizeTutorCitations(turn.content) : turn.content),
    [turn.content, turn.role],
  );
  const citationMap = useMemo(() => toCitationMap(turn.citations), [turn.citations]);
  const autoSkills = turn.autoSelectedSkillIds ?? [];

  return (
    <div className="ks-chat-turn min-w-0" data-testid={`tutor-turn-${turn.role}`}>
      <div className={cn("min-w-0 [overflow-wrap:anywhere]", turn.role === "user" && !editing &&
        "ml-auto w-fit max-w-[88%] rounded-[18px] bg-foreground/[0.065] px-4 py-2.5 dark:bg-foreground/[0.085]")}>
        {turn.role === "user" && turn.contextSnippet && (
          <div className="mb-2 border-l-2 border-foreground/25 pl-2.5 text-xs leading-relaxed text-muted-foreground">
            <div className="ks-prose-inline line-clamp-3 max-h-20" title={turn.contextSnippet}>
              <DocExcerpt text={turn.contextSnippet} />
            </div>
          </div>
        )}
        {turn.role === "assistant" && autoSkills.length > 0 && (
          <div
            data-testid="auto-selected-skills-badge"
            title={autoSkills.join(", ")}
            className="mb-1.5 inline-flex items-center gap-1 text-xs font-medium text-muted-foreground"
          >
            <Sparkles className="size-3 shrink-0" />
            <span>
              {t("tutor.autoSelectedSkills", {
                skills: autoSkills.map(id => skillNames.get(id) ?? id).join(", "),
              })}
            </span>
          </div>
        )}
        {turn.isStreaming && (
          <div className="mb-1.5 flex items-start gap-1.5 text-xs leading-5 text-muted-foreground"
            role="status" aria-atomic="true" data-testid="tutor-progress">
            <LoaderCircle aria-hidden className="mt-1 size-3 shrink-0 motion-safe:animate-spin" />
            <span>
              {t("tutor.progress." + (turn.progress?.phase ?? (turn.content ? "generating" : "preparing")))}
              {turn.progress?.phase === "generating" && <>
                {" · "}{turn.progress.sourceCount
                  ? t("tutor.progress.sources", { count: turn.progress.sourceCount })
                  : t("tutor.progress.noSources")}
                {turn.progress.contextTrimmed && <>{" · "}{t("tutor.progress.trimmed")}</>}
              </>}
            </span>
          </div>
        )}
        {turn.contextTrimmed && (!turn.isStreaming || turn.progress?.phase !== "generating") && (
          <div className="mb-1.5 text-xs leading-5 text-muted-foreground" title={t("tutor.progress.trimmedHint")}>
            {t("tutor.progress.trimmed")}
          </div>
        )}
        {turn.reasoning && (
          <details
            className="mb-3 text-[13px] leading-relaxed text-muted-foreground"
          >
            <summary className="cursor-pointer">{t("playground.reasoning")}</summary>
            <div className="mt-2 whitespace-pre-wrap border-l-2 border-foreground/15 pl-3">{turn.reasoning}</div>
          </details>
        )}
        {editing ? (
          <TutorQuestionEditor turn={turn} request={request} disabled={busy || !canSend} cancel={() => onEdit(null)} />
        ) : turn.role === "user" ? (
          <>
            <div className="whitespace-pre-wrap text-[15px] leading-relaxed [overflow-wrap:anywhere]">
              <DocExcerpt text={turn.content} />
            </div>
            {turn.finishReason && (
              <span className="text-xs text-muted-foreground">{t(`tutor.actions.${turn.finishReason}`)}</span>
            )}
          </>
        ) : (
          <>
            <div
              data-quick-note-answer={turn.id}
              data-conversation-id={sessionId}
              data-citations={JSON.stringify(turn.citations)}
            >
              {normalizedContent && <DocRenderer
                content={normalizedContent}
                citations={citationMap}
                autoResolveCitations={!turn.isStreaming}
                onNavigateCitation={onNavigateCitation}
              />}
            </div>
            {!turn.isStreaming && <CitationList citations={turn.citations} onNavigate={onNavigateCitation} />}
          </>
        )}
        {turn.error && <div role="alert" className="mt-1 border-l-2 border-destructive/60 pl-3 text-sm leading-relaxed text-muted-foreground">{turn.error}</div>}
      </div>
      {!turn.isStreaming && !editing && (
        <div className={cn("mt-1 flex flex-wrap items-center gap-0.5",
          turn.role === "user" ? "justify-end" : "-ml-1.5",
          !turn.error && !turn.finishReason && !question?.finishReason && "ks-chat-actions")}>
          <TutorMessageActions
            turn={turn}
            question={question}
            request={request}
            busy={busy}
            canSend={canSend}
            edit={() => onEdit(turn.id)}
            onCopyError={onCopyError}
          />
          {canSaveTurn && onSaveTurnNote && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              data-testid={`tutor-save-turn-note-btn-${turn.id}`}
              disabled={isSavingTurn}
              onClick={() => onSaveTurnNote(turn.id)}
              aria-label={t("tutor.saveToNote")}
              title={t("tutor.saveToNote")}
              className="size-7 p-0 text-muted-foreground hover:text-foreground"
            >
              <NotebookPen className="size-3.5" />
            </Button>
          )}
        </div>
      )}
    </div>
  );
});

export function TutorChatPane({
  sessionId,
  draftCourseId,
  draftMaterialId,
  messages,
  pendingTurn,
  isStreaming,
  hasModel,
  modelLabel,
  modelProviderId,
  modelPinned,
  onModelChange,
  onCoach,
  placeholder,
  emptyTitle,
  emptyDesc,
  quickPrompts,
  smartSkillMode,
  onSmartSkillModeChange,
  newDraftKey,
  onStartDraft,
  draftPrompt,
  onDraftPromptConsumed,
  onBeforeNavigateArtifact,
  onSend,
  followUps,
  onReset,
  streamError,
  onCancel,
  onNavigateCitation,
  onBeforeNavigateSettings,
  headerExtra,
  skills,
  className,
}: TutorChatPaneProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const closePicker = useCallback((focusInput = false) => {
    setPickerOpen(false);
    if (focusInput) requestAnimationFrame(() => textareaRef.current?.focus());
  }, []);
  useEffect(() => closePicker(), [sessionId, closePicker]);
  const { data: providers = [], isLoading } = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
    enabled: Boolean(modelProviderId) || pickerOpen,
    staleTime: 60_000,
  });
  const plan = providers.find((p) => p.id === modelProviderId && p.kind === "chatgpt");
  const qc = useQueryClient();
  const draftKey = sessionId ?? newDraftKey ?? null;
  const draft = useMemo(() => tutorDraft(qc, draftKey), [qc, draftKey]);
  const { input, suggestion, recalled, queueSending } = useStore(draft);
  const activeDraft = useRef(draft);
  const stopping = !!pendingTurn?.stopping && pendingTurn.sessionId === sessionId;
  const [editing, setEditing] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<HistoryAction | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const activeSession = useRef(sessionId);
  const revision = useRef(0);
  const [submitting, setSubmitting] = useState(false);
  const sendLock = useRef(false);
  function onOpenModelPicker() {
    if (!sendLock.current && onModelChange) setPickerOpen(true);
  }
  const [savedNoteArtifact, setSavedNoteArtifact] = useState<ArtifactDetail | null>(null);
  const [saveNoteError, setSaveNoteError] = useState<string | null>(null);
  const { viewport, syncScroll, jumpToLatest, handleScroll, jumpButton } = useConversationScroll();

  const turns = useMemo(
    () => mergeDisplayTurns(messages, pendingTurn, sessionId),
    [messages, pendingTurn, sessionId],
  );
  const skillNames = useSkillNames(turns.some(turn => !!turn.autoSelectedSkillIds?.length));

  // The first send promotes a draft to a real session. All other switches
  // invalidate work that may still finish in the previous conversation.
  const pendingSessionId = pendingTurn?.sessionId;
  useEffect(() => {
    if (activeSession.current === sessionId) return;
    const promoted = !activeSession.current && sessionId === pendingSessionId;
    activeSession.current = sessionId;
    if (promoted) {
      draft.setState(activeDraft.current.getState());
      if (newDraftKey) dropTutorDraft(qc, newDraftKey);
    }
    activeDraft.current = draft;
    if (promoted) return;
    revision.current += 1;
    sendLock.current = false;
    jumpToLatest();
    setSubmitting(false);
    setEditing(null);
    setConfirmation(null);
    setActionError(null);
    setSavedNoteArtifact(null);
    setSaveNoteError(null);
  }, [sessionId, pendingSessionId, draft, jumpToLatest, qc, newDraftKey]);

  useEffect(() => () => { revision.current += 1; }, []);

  // The same conversation can be revised in the other tutor surface, or
  // another failed preflight can replace a provisional message ID.
  useEffect(() => {
    if (editing && !turns.some(turn => turn.id === editing)) setEditing(null);
  }, [editing, turns]);

  // A new selection can replace an untouched template. Protect every learner edit
  // and any response copied from a self-check, even before its first keystroke.
  const hasConflict = !!draftPrompt?.trim() && !!input.trim()
    && (input !== draftPrompt && input !== suggestion || !!recalled);
  const acceptPrompt = useCallback(() => {
    if (!draftPrompt) return;
    draft.setState({
      input: draftPrompt, recalled: null,
      suggestion: draftPrompt.startsWith("/check ") ? undefined : draftPrompt,
    });
    onDraftPromptConsumed?.();
  }, [draft, draftPrompt, onDraftPromptConsumed]);
  useEffect(() => {
    if (draftPrompt?.trim() && !hasConflict) acceptPrompt();
  }, [acceptPrompt, draftPrompt, hasConflict]);

  const saveNoteMutation = useMutation({
    mutationFn: (messageIds?: string[]) =>
      api.tutorSaveToNote({
        sessionId: sessionId!,
        messageIds: messageIds ?? null,
      }),
    onMutate: () => {
      setSaveNoteError(null);
      setSavedNoteArtifact(null);
    },
    onSuccess: async (detail) => {
      if (activeSession.current === sessionId) setSavedNoteArtifact(detail);
      await invalidateAfterArtifactMutation(qc);
    },
    onError: (err) => {
      if (activeSession.current === sessionId) setSaveNoteError(errorText(err));
    },
  });

  useLayoutEffect(syncScroll, [turns, syncScroll]);

  useEffect(() => {
    const el = viewport.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const pane = el.parentElement;
    const input = pane?.querySelector<HTMLElement>(".ks-tutor-input");
    const boundary = pane?.closest("[data-quick-note-rail]") ?? pane;
    const observer = new ResizeObserver(() => {
      syncScroll();
      // The new-chat composer can be centered, and a docked note can move
      // the drawer composer up. Its actual headroom is smaller than 100vh.
      if (boundary && input) {
        const room = input.getBoundingClientRect().top - boundary.getBoundingClientRect().top - 16;
        input.style.setProperty("--ks-menu-room", Math.max(88, Math.floor(room)) + "px");
      }
    });
    observer.observe(el);
    if (input) observer.observe(input);
    if (boundary) observer.observe(boundary);
    return () => observer.disconnect();
  }, [viewport, syncScroll]);

  async function submitText(raw: string, targetPage?: number, original?: DisplayTutorTurn | null) {
    const trimmed = raw.trim();
    if (!trimmed || !hasModel || editing || confirmation) return;
    // A recalled page-summary action becomes a study question once the
    // learner explicitly chooses a different command.
    const page = studyPrefix(trimmed) ? undefined : original?.targetPage ?? targetPage;
    if (isStreaming) {
      if (!sessionId || !followUps || !pendingTurn?.run || pendingTurn.sessionId !== sessionId || pendingTurn.done) return;
      if (sendLock.current && trimmed === pendingTurn.userContent) return;
      const snapshot = followUps.buildInput(sessionId, trimmed, page,
        original ? { contextSnippet: original.contextSnippet ?? null } : undefined);
      enqueueFollowUp(draft, snapshot, pendingTurn.run);
      return;
    }
    if (sendLock.current || queueSending) return;
    const start = revision.current;
    setActionError(null);
    jumpToLatest();
    sendLock.current = true;
    setSubmitting(true);
    try {
      const accepted = original
        ? await onSend(trimmed, page, { contextSnippet: original.contextSnippet ?? null })
        : await onSend(trimmed, page);
      // A delayed send must not clear newer edits or an unrelated quick-prompt draft.
      if (accepted !== false) {
        const sentDraft = !sessionId && revision.current === start ? activeDraft.current : draft;
        if (sentDraft.getState().input === raw) sentDraft.setState({ input: "", recalled: null });
        else if (original && sentDraft.getState().recalled === original) sentDraft.setState({ recalled: null });
      }
    } catch (err) {
      if (revision.current === start) setActionError(errorText(err));
    } finally {
      if (revision.current === start) {
        sendLock.current = false;
        setSubmitting(false);
      }
    }
  }

  async function runAction(action: HistoryAction) {
    if (!sessionId || sendLock.current || isStreaming || stopping) return;
    const { kind, question, text, expectedLastMessageId } = action;
    const local = question.id.startsWith("pending-");
    if (!local && !expectedLastMessageId) return;
    const start = revision.current;
    sendLock.current = true;
    setSubmitting(true);
    setActionError(null);
    try {
      if (kind === "recall") {
        if (local) {
          onReset?.();
        } else {
          const detail = await api.tutorTurnRecall(sessionId, question.id, expectedLastMessageId!);
          const queryKey = ["tutorSession", sessionId];
          await qc.cancelQueries({ queryKey });
          qc.setQueryData(queryKey, detail);
          notifyTutorHistoryChange(sessionId);
          void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
        }
        // The original conversation owns this result even after a switch or unmount.
        draft.setState(({ input: current }) => ({
          input: current === input || !current ? text : text + "\n" + current,
          recalled: question,
        }));
        if (revision.current !== start) return;
        requestAnimationFrame(() => {
          if (revision.current === start) textareaRef.current?.focus();
        });
      } else {
        if (!hasModel) return;
        const page = kind === "resend" && studyPrefix(text) ? undefined : question.targetPage ?? undefined;
        const accepted = await onSend(text, page, {
          contextSnippet: question.contextSnippet ?? null,
          ...(local ? {} : { replaceFromMessageId: question.id, expectedLastMessageId }),
        });
        if (revision.current !== start || accepted === false) return;
        if (local && draft.getState().input.trim() === question.content) {
          draft.setState({ input: "", recalled: null });
        }
      }
      if (revision.current === start) {
        setEditing(null);
        jumpToLatest();
      }
    } catch (err) {
      void qc.invalidateQueries({ queryKey: ["tutorSession", sessionId] });
      if (revision.current === start) setActionError(errorText(err));
    } finally {
      if (revision.current === start) {
        sendLock.current = false;
        setSubmitting(false);
        setConfirmation(null);
      }
    }
  }

  const request: RequestAction = (kind, question, text = question.content) => {
    if (isStreaming || stopping || sendLock.current || !sessionId || confirmation) return;
    const visible = turns.filter(turn => turn.content.trim() && !turn.id.startsWith("pending-"));
    const expectedLastMessageId = visible[visible.length - 1]?.id;
    const replacesDraft = kind === "recall" && !!input.trim() && input.trim() !== text;
    const affectsHistory = !question.id.startsWith("pending-") && question.id !== expectedLastMessageId;
    const action = { kind, question, text, expectedLastMessageId, replacesDraft, affectsHistory };
    if (affectsHistory || replacesDraft) setConfirmation(action);
    else void runAction(action);
  };
  const study = turns.length === 0 ? studyPrefix(input)?.skill : undefined;
  const messageError = actionError ?? (streamError !== pendingTurn?.error ? streamError : null);

  const studyArea = useStudyArea(isStreaming || stopping || submitting || saveNoteMutation.isPending || pickerOpen
    ? null : { kind: "tutor", entityId: sessionId,
      courseId: sessionId ? null : draftCourseId, materialId: sessionId ? null : draftMaterialId });
  return (
    <div data-study-area={studyArea} data-empty={turns.length === 0} className={cn("ks-chat flex min-h-0 min-w-0 flex-1 flex-col", className)}>
      {headerExtra}

      <div
        ref={viewport}
        data-quick-note-tutor-messages
        onScroll={handleScroll}
        className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 pb-2 pt-5"
      >
        {turns.length === 0 ? (
          !hasModel ? (
            <div
              data-testid="tutor-no-model-empty"
              className="ks-chat-welcome flex min-h-full flex-col items-center justify-center gap-3 px-2 text-center"
            >
              <div className="space-y-1.5">
                <h3 className="ks-prompt-title">{t("tutor.setupTitle")}</h3>
                <p className="ks-hint text-balance">{t("playground.noModel")}</p>
              </div>
              <Link
                to="/settings?tab=models"
                onClick={onBeforeNavigateSettings}
                className={buttonVariants({ variant: "secondary", size: "sm" })}
              >
                {t("playground.goSettings")}
              </Link>
            </div>
          ) : (
            <div className="ks-chat-welcome flex min-h-full flex-col items-center justify-center gap-4 px-2 text-center">
              <div className="ks-chat-intro max-w-xs space-y-2">
                <h3 className="ks-prompt-title text-xl">
                  {study ? t("tutor.study." + study.id + ".title") : emptyTitle ?? t("tutor.emptyTitle")}
                </h3>
                <p className="ks-hint text-balance">
                  {study ? t("tutor.study." + study.id + ".hint") : emptyDesc ?? t("tutor.emptyDesc")}
                </p>
              </div>
              {!study && quickPrompts && quickPrompts.length > 0 && (
                <div className="flex max-w-lg flex-wrap justify-center gap-1">
                  {quickPrompts.map((qp) => (
                    <button
                      key={qp.label}
                      type="button"
                      disabled={submitting || isStreaming}
                      onClick={() => void submitText(qp.prompt, qp.targetPage)}
                      className="inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-[13px] text-foreground/80 transition-colors hover:bg-foreground/6 hover:text-foreground"
                    >
                      {qp.label}<ArrowUpRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                    </button>
                  ))}
                </div>
              )}
            </div>
          )
        ) : (
          <div className="mx-auto flex w-full max-w-[48rem] flex-col gap-3">
            {turns.map((turn, index) => (
              <TutorTurnRow
                key={turn.id}
                sessionId={sessionId}
                turn={turn}
                skillNames={skillNames}
                question={turn.role === "assistant"
                  ? (turns[index - 1]?.role === "user" ? turns[index - 1] : undefined)
                  : (turns[index + 1]?.role !== "assistant" ? turn : undefined)}
                request={request}
                editing={editing === turn.id}
                onEdit={setEditing}
                busy={isStreaming || stopping || submitting || !sessionId || (!!editing && editing !== turn.id)}
                canSend={hasModel}
                onCopyError={() => setActionError(t("tutor.actions.copyFailed"))}
                canSaveTurn={
                  Boolean(sessionId) &&
                  turn.role === "assistant" &&
                  !turn.isStreaming &&
                  !turn.error &&
                  !turn.id.startsWith("pending-")
                }
                isSavingTurn={saveNoteMutation.isPending || submitting}
                onSaveTurnNote={(msgId) => saveNoteMutation.mutate([msgId])}
                onNavigateCitation={onNavigateCitation}
              />
            ))}
          </div>
        )}
      </div>

      {turns.length > 0 && <div data-quick-note-tutor-gap className="relative shrink-0">{jumpButton}</div>}
      <div data-quick-note-tutor-composer className="mx-auto w-full max-w-[51rem] shrink-0 px-3.5 pb-3.5 pt-2">
        {messageError && <div role="alert" className="mb-2 text-xs text-destructive">{messageError}</div>}
        {followUps && sessionId && (
          <TutorFollowUps key={sessionId} draft={draft} sessionId={sessionId} pending={pendingTurn}
            streaming={isStreaming} blocked={submitting || stopping || !!editing || !!confirmation || !hasModel}
            send={followUps.send} />
        )}
        {recalled && (
          <div className="mb-2 flex items-center gap-1 rounded-md bg-muted/60 px-2 py-1 text-xs text-muted-foreground">
            <Quote className="size-3 shrink-0" />
            <span className="min-w-0 flex-1 truncate" title={recalled.contextSnippet ?? undefined}>
              {t("tutor.actions.originalContext")}
              {recalled.targetPage && " · " + t("tutor.pageBadge", { page: recalled.targetPage })}
              {recalled.contextSnippet && " · " + recalled.contextSnippet}
            </span>
            <Button type="button" variant="ghost" size="icon" className="size-5" disabled={submitting}
              title={t("tutor.actions.useCurrentContext")} aria-label={t("tutor.actions.useCurrentContext")}
              onClick={() => draft.setState({ recalled: null })}>
              <X className="size-3" />
            </Button>
          </div>
        )}
        {!hasModel && turns.length > 0 && (
          <div
            data-testid="tutor-no-model-banner"
            className="mb-1 flex flex-wrap items-center justify-between gap-1 px-1.5 text-xs text-muted-foreground"
          >
            <span>{t("playground.noModel")}</span>
            <Link
              to="/settings?tab=models"
              onClick={onBeforeNavigateSettings}
              className={buttonVariants({ variant: "ghost", size: "sm", className: "px-1.5 text-xs text-primary-text" })}
            >
              {t("playground.goSettings")}
            </Link>
          </div>
        )}
        {saveNoteError && (
          <div
            role="alert"
            data-testid="tutor-save-note-error"
            className="mb-2 px-2 py-1 text-xs text-destructive"
          >
            {saveNoteError}
          </div>
        )}
        {savedNoteArtifact && (
          <div
            role="status"
            data-testid="tutor-saved-note-banner"
            className="mb-1 flex flex-wrap items-center justify-between gap-1 px-1.5 text-xs text-muted-foreground"
          >
            <div className="flex min-w-0 items-center gap-1.5">
              <CheckCircle2 className="size-3.5 shrink-0" />
              <span className="truncate font-medium">
                {t("tutor.saveToNoteSuccess")}: {savedNoteArtifact.summary.title}
              </span>
            </div>
            <Link
              to={`/artifacts/${savedNoteArtifact.summary.id}`}
              data-testid="tutor-open-saved-note-btn"
              onClick={onBeforeNavigateArtifact}
              className={buttonVariants({ variant: "ghost", size: "sm", className: "px-1.5 text-xs" })}
            >
              <ExternalLink className="size-3.5" />
              {t("tutor.openNote")}
            </Link>
          </div>
        )}
        <TutorComposer
          field={textareaRef}
          history={recalled ? undefined : messages}
          input={input}
          onInput={value => {
            if (!sessionId && value) onStartDraft?.();
            draft.setState({ input: value, suggestion: undefined, ...(!value && { recalled: null }) });
          }}
          placeholder={placeholder ?? t("tutor.placeholder")}
          skills={skills}
          smart={smartSkillMode}
          onSmartChange={onSmartSkillModeChange}
          onModelCommand={onOpenModelPicker}
          onCoach={onCoach}
          hasModel={hasModel}
          streaming={isStreaming}
          canQueue={!!followUps && !!sessionId && pendingTurn?.sessionId === sessionId && !!pendingTurn.run
            && !pendingTurn.done && !(submitting && pendingTurn.userContent === input.trim())}
          submitting={submitting || !!editing}
          onSend={() => void submitText(input, undefined, recalled)}
          onCancel={() => {
            draft.setState({ queueAfter: null });
            void onCancel();
          }}
          modelPicker={onModelChange ? (
            <TutorModelPicker
              providers={providers}
              loading={isLoading}
              model={modelLabel}
              providerId={modelProviderId}
              pinned={Boolean(modelPinned)}
              open={pickerOpen}
              disabled={submitting}
              onOpen={onOpenModelPicker}
              onClose={closePicker}
              onChange={onModelChange}
              onSettings={onBeforeNavigateSettings}
            />
          ) : <span className="truncate">{modelLabel}</span>}
          saveNote={sessionId && turns.some(turn => !turn.id.startsWith("pending-")) && (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-8 rounded-full"
              title={t("tutor.saveSession")}
              aria-label={saveNoteMutation.isPending ? t("tutor.savingNote") : t("tutor.saveSession")}
              data-testid="tutor-save-to-note-btn"
              disabled={isStreaming || submitting || saveNoteMutation.isPending}
              onClick={() => saveNoteMutation.mutate(undefined)}
            >
              <NotebookPen className="size-3.5" />
            </Button>
          )}
        />
        {plan && (
          <div className="mt-2 px-1.5 text-[11px] text-muted-foreground">
            <ChatGptUsage provider={plan} />
          </div>
        )}
      </div>
      {hasConflict && draftPrompt && !confirmation && (
        <ConfirmModal
          isOpen
          variant="default"
          title={t("tutor.actions.incomingQuestion")}
          description={t("tutor.actions.confirmDraft")}
          confirmLabel={t("tutor.actions.replaceDraft")}
          cancelLabel={t("tutor.actions.keepDraft")}
          onCancel={() => onDraftPromptConsumed?.(true)}
          onConfirm={acceptPrompt}
        />
      )}
      {confirmation && (
        <ConfirmModal
          isOpen
          title={t(`tutor.actions.${confirmation.kind}`)}
          description={[
            confirmation.affectsHistory && t(confirmation.kind === "recall" ? "tutor.actions.confirmRecall" : "tutor.actions.confirmReplace"),
            confirmation.replacesDraft && t("tutor.actions.confirmDraft"),
          ].filter(Boolean).join(" ")}
          confirmLabel={t(`tutor.actions.${confirmation.kind}`)}
          isPending={submitting}
          onCancel={() => setConfirmation(null)}
          onConfirm={() => void runAction(confirmation)}
        />
      )}
    </div>
  );
}
