import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChatGptUsage } from "@/components/ChatGptUsage";
import { Bot, CheckCircle2, ExternalLink, NotebookPen, Quote, Sparkles, User } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { DocRenderer } from "@/components/DocRenderer";
import { Button, buttonVariants } from "@/components/ui/button";
import { TutorModelPicker } from "./TutorModelPicker";
import { TutorComposer, type TutorSkills } from "./TutorComposer";
import { useErrorText } from "@/lib/errors";
import { api, type ArtifactDetail, type ModelRef, type ResolvedChunk, type TutorMessage, type Usage } from "@/lib/ipc";
import { invalidateAfterArtifactMutation } from "@/lib/learningCacheSync";
import { CitationList } from "./CitationList";
import { normalizeTutorCitations, parseCitationsJson, toCitationMap } from "./citationNormalize";
import type { PendingTutorTurn } from "./useTutorStream";

export interface DisplayTutorTurn {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  contextSnippet?: string | null;
  reasoning?: string | null;
  citations: ResolvedChunk[];
  autoSelectedSkillIds?: string[];
  error?: string | null;
  isStreaming?: boolean;
}

export interface QuickPromptItem {
  label: string;
  prompt: string;
  targetPage?: number;
}

export interface TutorChatPaneProps {
  sessionId: string | null;
  messages: TutorMessage[];
  pendingTurn: PendingTutorTurn | null;
  isStreaming: boolean;
  lastUsage: Usage | null;
  hasModel: boolean;
  modelLabel?: string | null;
  modelProviderId?: string;
  modelPinned?: boolean;
  onModelChange?: (ref: ModelRef | null) => void;
  placeholder?: string;
  emptyTitle?: string;
  emptyDesc?: string;
  quickPrompts?: QuickPromptItem[];
  smartSkillMode?: boolean;
  onSmartSkillModeChange?: (enabled: boolean) => void;
  draftPrompt?: string;
  onDraftPromptConsumed?: () => void;
  onBeforeNavigateArtifact?: () => void;
  onSend: (text: string, targetPage?: number) => Promise<boolean | void>;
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
  const activePending =
    pendingTurn && (!sessionId || pendingTurn.sessionId === sessionId) ? pendingTurn : null;

  const base: DisplayTutorTurn[] = [];
  let matchedPendingUser = false;
  let matchedPendingAst = false;

  for (const m of messages) {
    if (m.role === "system") continue;
    const msgCitations =
      m.citations && m.citations.length > 0 ? m.citations : parseCitationsJson(m.citationsJson);

    if (activePending && m.id === activePending.userMessageId) {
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
  canSaveTurn,
  isSavingTurn,
  onSaveTurnNote,
  onNavigateCitation,
}: {
  turn: DisplayTutorTurn;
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
    <div className="flex gap-3" data-testid={`tutor-turn-${turn.role}`}>
      <div className="mt-1 shrink-0 self-start rounded-full bg-muted p-1.5">
        {turn.role === "user" ? (
          <User className="size-4" />
        ) : (
          <Bot className="size-4 text-primary" />
        )}
      </div>
      <div className="min-w-0 flex-1">
        {turn.role === "user" && turn.contextSnippet && (
          <div className="mb-1.5 flex items-start gap-1.5 rounded-md border border-border/70 bg-muted/50 px-2.5 py-1.5 text-xs text-muted-foreground">
            <Quote className="mt-0.5 size-3 shrink-0 text-primary" />
            <span className="line-clamp-2">{turn.contextSnippet}</span>
          </div>
        )}
        {turn.role === "assistant" && autoSkills.length > 0 && (
          <div
            data-testid="auto-selected-skills-badge"
            className="mb-1.5 inline-flex items-center gap-1 rounded-full border border-primary/30 bg-primary/10 px-2.5 py-0.5 text-[11px] font-medium text-primary"
          >
            <Sparkles className="size-3 shrink-0" />
            <span>
              {t("tutor.autoSelectedSkills", {
                skills: autoSkills.join(", "),
              })}
            </span>
          </div>
        )}
        {turn.reasoning && (
          <details
            className="mb-2 rounded-md bg-muted/60 p-2 text-xs text-muted-foreground"
            open={!turn.content}
          >
            <summary className="cursor-pointer">{t("playground.reasoning")}</summary>
            <div className="mt-1 whitespace-pre-wrap">{turn.reasoning}</div>
          </details>
        )}
        {turn.role === "user" ? (
          <div className="whitespace-pre-wrap text-sm">{turn.content}</div>
        ) : (
          <>
            <DocRenderer
              content={normalizedContent || (turn.error ? "" : "…")}
              citations={citationMap}
              autoResolveCitations={!turn.isStreaming}
              onNavigateCitation={onNavigateCitation}
            />
            {!turn.isStreaming && (
              <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0 flex-1">
                  <CitationList citations={turn.citations} onNavigate={onNavigateCitation} />
                </div>
                {canSaveTurn && onSaveTurnNote && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    data-testid={`tutor-save-turn-note-btn-${turn.id}`}
                    disabled={isSavingTurn}
                    onClick={() => onSaveTurnNote(turn.id)}
                    className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
                  >
                    <NotebookPen className="size-3.5" />
                    {t("tutor.saveToNote")}
                  </Button>
                )}
              </div>
            )}
          </>
        )}
        {turn.error && <div className="mt-1 text-sm text-destructive">{turn.error}</div>}
      </div>
    </div>
  );
});

export function TutorChatPane({
  sessionId,
  messages,
  pendingTurn,
  isStreaming,
  lastUsage,
  hasModel,
  modelLabel,
  modelProviderId,
  modelPinned,
  onModelChange,
  placeholder,
  emptyTitle,
  emptyDesc,
  quickPrompts,
  smartSkillMode,
  onSmartSkillModeChange,
  draftPrompt,
  onDraftPromptConsumed,
  onBeforeNavigateArtifact,
  onSend,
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
  const [input, setInput] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const sendLock = useRef(false);
  function onOpenModelPicker() {
    if (!sendLock.current && onModelChange) setPickerOpen(true);
  }
  const [savedNoteArtifact, setSavedNoteArtifact] = useState<ArtifactDetail | null>(null);
  const [saveNoteError, setSaveNoteError] = useState<string | null>(null);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const bottomAnchorRef = useRef<HTMLDivElement | null>(null);
  const shouldAutoScrollRef = useRef(true);

  const turns = useMemo(
    () => mergeDisplayTurns(messages, pendingTurn, sessionId),
    [messages, pendingTurn, sessionId],
  );

  useEffect(() => {
    setSavedNoteArtifact(null);
    setSaveNoteError(null);
  }, [sessionId]);

  useEffect(() => {
    if (draftPrompt && draftPrompt.trim()) {
      setInput(draftPrompt);
      onDraftPromptConsumed?.();
    }
  }, [draftPrompt, onDraftPromptConsumed]);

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
      setSavedNoteArtifact(detail);
      await invalidateAfterArtifactMutation(qc, { includeResearch: true });
    },
    onError: (err) => setSaveNoteError(errorText(err)),
  });

  useEffect(() => {
    if (turns.length === 0 || !shouldAutoScrollRef.current) return;
    bottomAnchorRef.current?.scrollIntoView?.({ block: "end" });
  }, [turns]);

  function handleScroll() {
    const el = scrollContainerRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    shouldAutoScrollRef.current = distance < 64;
  }

  async function submitText(raw: string, targetPage?: number) {
    const trimmed = raw.trim();
    if (!trimmed || isStreaming || !hasModel || sendLock.current) return;
    shouldAutoScrollRef.current = true;
    sendLock.current = true;
    setSubmitting(true);
    try {
      const accepted = await onSend(trimmed, targetPage);
      // A delayed send must not clear newer edits or an unrelated quick-prompt draft.
      if (accepted !== false) setInput((current) => (current === raw ? "" : current));
    } finally {
      sendLock.current = false;
      setSubmitting(false);
    }
  }

  return (
    <div className={`flex min-h-0 flex-1 flex-col ${className ?? ""}`}>
      {headerExtra}

      <div
        ref={scrollContainerRef}
        onScroll={handleScroll}
        className="min-h-0 flex-1 overflow-y-auto p-4"
      >
        {turns.length === 0 ? (
          !hasModel ? (
            <div
              data-testid="tutor-no-model-empty"
              className="flex min-h-full flex-col items-center justify-center gap-3 px-2 text-center"
            >
              <div className="space-y-1.5">
                <h3 className="ks-prompt-title">{t("tutor.setupTitle")}</h3>
                <p className="ks-hint text-balance">{t("playground.noModel")}</p>
              </div>
              <Link
                to="/settings?tab=models"
                onClick={onBeforeNavigateSettings}
                className={buttonVariants({ variant: "outline", size: "sm" })}
              >
                {t("playground.goSettings")}
              </Link>
            </div>
          ) : (
            <div className="flex min-h-full flex-col items-center justify-center gap-4 px-2 text-center">
              <div className="rounded-full bg-primary/10 p-3 text-primary">
                <Bot className="size-6" />
              </div>
              <div className="max-w-sm space-y-2">
                <h3 className="ks-prompt-title text-xl">
                  {emptyTitle ?? t("tutor.emptyTitle")}
                </h3>
                <p className="ks-hint text-balance">{emptyDesc ?? t("tutor.emptyDesc")}</p>
              </div>
              {quickPrompts && quickPrompts.length > 0 && (
                <div className="flex max-w-lg flex-wrap justify-center gap-2">
                  {quickPrompts.map((qp) => (
                    <button
                      key={qp.label}
                      type="button"
                      disabled={submitting || isStreaming}
                      onClick={() => void submitText(qp.prompt, qp.targetPage)}
                      className="ks-glass-surface rounded-full border border-[var(--ks-glass-border)] px-3 py-1.5 text-xs text-foreground transition-colors hover:border-primary/50 hover:bg-accent/70"
                    >
                      {qp.label}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )
        ) : (
          <div className="flex flex-col gap-4">
            {turns.map((turn) => (
              <TutorTurnRow
                key={turn.id}
                turn={turn}
                canSaveTurn={
                  Boolean(sessionId) &&
                  turn.role === "assistant" &&
                  !turn.isStreaming &&
                  !turn.error &&
                  !turn.id.startsWith("pending-")
                }
                isSavingTurn={saveNoteMutation.isPending}
                onSaveTurnNote={(msgId) => saveNoteMutation.mutate([msgId])}
                onNavigateCitation={onNavigateCitation}
              />
            ))}
            <div ref={bottomAnchorRef} />
          </div>
        )}
      </div>

      <div className="ks-glass-surface border-t border-border/60 p-3">
        {!hasModel && turns.length > 0 && (
          <div
            data-testid="tutor-no-model-banner"
            className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted/50 px-3 py-2 text-xs text-muted-foreground"
          >
            <span>{t("playground.noModel")}</span>
            <Link
              to="/settings?tab=models"
              onClick={onBeforeNavigateSettings}
              className={buttonVariants({ variant: "outline", size: "sm" })}
            >
              {t("playground.goSettings")}
            </Link>
          </div>
        )}
        {saveNoteError && (
          <div
            role="alert"
            data-testid="tutor-save-note-error"
            className="mb-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            {saveNoteError}
          </div>
        )}
        {savedNoteArtifact && (
          <div
            role="status"
            data-testid="tutor-saved-note-banner"
            className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-md border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300"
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
              className={buttonVariants({ variant: "outline", size: "sm" })}
            >
              <ExternalLink className="size-3.5" />
              {t("tutor.openNote")}
            </Link>
          </div>
        )}
        <TutorComposer
          field={textareaRef}
          input={input}
          onInput={setInput}
          placeholder={placeholder ?? t("tutor.placeholder")}
          skills={skills}
          smart={smartSkillMode}
          onSmartChange={onSmartSkillModeChange}
          onModelCommand={onOpenModelPicker}
          hasModel={hasModel}
          streaming={isStreaming}
          submitting={submitting}
          onSend={() => void submitText(input)}
          onCancel={() => void onCancel()}
          saveNote={sessionId && turns.length > 0 && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="tutor-save-to-note-btn"
              disabled={isStreaming || saveNoteMutation.isPending}
              onClick={() => saveNoteMutation.mutate(undefined)}
            >
              <NotebookPen className="size-3.5" />
              {saveNoteMutation.isPending ? t("tutor.savingNote") : t("tutor.saveToNote")}
            </Button>
          )}
        />
        <div className="relative mt-1 flex min-h-4 flex-wrap items-center justify-between gap-x-2 gap-y-1 text-xs text-muted-foreground">
          {onModelChange ? (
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
          {plan && <ChatGptUsage provider={plan} />}
          {lastUsage && (
            <span>
              {t("playground.usage", {
                prompt: lastUsage.promptTokens,
                completion: lastUsage.completionTokens,
              })}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}
