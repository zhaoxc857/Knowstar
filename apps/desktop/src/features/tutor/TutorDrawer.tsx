import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { createPortal } from "react-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Brain, ChevronDown, Expand, PanelRightClose, Quote, SquarePen, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type ResolvedChunk, type TutorSession } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import {
  isSameTutorScope,
  MAX_TUTOR_PANEL_WIDTH,
  MIN_TUTOR_PANEL_WIDTH,
  useTutorDrawerStore,
} from "@/stores/tutorDrawerStore";
import { useUiStyleStore } from "@/stores/uiStyleStore";
import { AgentMemoryModal } from "@/components/AgentMemoryModal";
import { TutorChatPane, type QuickPromptItem, type TutorResendContext } from "./TutorChatPane";
import { TutorSessionRename } from "./TutorSessionRename";
import { useTutorModel } from "./useTutorModel";
import {
  toAddonSelectorScopeKind,
  useDeleteTutorSessionMutation,
  useSmartSkillModeSync,
} from "./tutorSessionHelpers";
import { useTutorStream } from "./useTutorStream";

export function TutorDrawer({ maxWidth = MAX_TUTOR_PANEL_WIDTH }: { maxWidth?: number }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const errorText = useErrorText();

  const {
    isOpen,
    panelWidth: preferredWidth,
    context,
    selectedSessionId,
    draftPrompt,
    closeTutor,
    setPanelWidth,
    resetPanelWidth,
    setContext,
    selectSession,
    setDraftPrompt,
  } = useTutorDrawerStore();
  const panelWidth = Math.min(preferredWidth, maxWidth);
  const uiStyle = useUiStyleStore();
  const isFloatingChrome = uiStyle.chromeLayout === "floating";
  const zenPeek = uiStyle.zenPeek;

  const [isNewDraft, setIsNewDraft] = useState(false);
  const creatingSession = useRef<symbol | null>(null);
  const scopeKey = JSON.stringify([
    context.scopeType, context.scopeId, context.materialId,
    context.kpId, context.mistakeId, context.artifactId,
  ]);
  const [confirmDeleteSession, setConfirmDeleteSession] = useState<TutorSession | null>(null);
  const [memoryModalOpen, setMemoryModalOpen] = useState(false);
  const [drawerError, setDrawerError] = useState<string | null>(null);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [isResizing, setIsResizing] = useState(false);
  const resizeDragRef = useRef<{ startX: number; startWidth: number } | null>(null);
  const { smartSkillMode, setSmartSkillMode } = useSmartSkillModeSync();

  const stream = useTutorStream();

  const settingsQuery = useQuery({
    queryKey: ["settings"],
    queryFn: api.settingsGet,
    enabled: isOpen,
  });

  const sessionsQuery = useQuery({
    queryKey: ["tutorSessions", context.scopeType, context.scopeId ?? null],
    queryFn: async () =>
      (await api.tutorSessionList({
        scopeType: context.scopeType,
        scopeId: context.scopeId ?? null,
      })) ?? [],
    enabled: isOpen,
  });

  const matchingSessions = useMemo(() => {
    const list = sessionsQuery.data ?? [];
    return list.filter((s) => {
      if (context.materialId) {
        if (s.materialId !== context.materialId) return false;
      } else if (
        context.scopeType !== "material" &&
        s.materialId
      ) {
        return false;
      }
      if (context.kpId) {
        if (s.kpId !== context.kpId) return false;
      } else if (context.scopeType !== "kp" && s.kpId) {
        return false;
      }
      if (context.mistakeId) {
        if (s.mistakeId !== context.mistakeId) return false;
      } else if (context.scopeType !== "mistake" && s.mistakeId) {
        return false;
      }
      if (context.artifactId) {
        if (s.artifactId !== context.artifactId) return false;
      } else if (context.scopeType !== "artifact" && s.artifactId) {
        return false;
      }
      return true;
    });
  }, [context, sessionsQuery.data]);

  const effectiveSessionId = useMemo(() => {
    if (selectedSessionId) return selectedSessionId;
    if (!isNewDraft && matchingSessions.length > 0) {
      return matchingSessions[0].id;
    }
    return null;
  }, [isNewDraft, matchingSessions, selectedSessionId]);

  // Keep the default selection stable if another window updates the session list.
  useEffect(() => {
    if (isOpen && !selectedSessionId && effectiveSessionId && !creatingSession.current) {
      selectSession(effectiveSessionId);
    }
  }, [effectiveSessionId, isOpen, selectSession, selectedSessionId]);

  const sessionDetailQuery = useQuery({
    queryKey: ["tutorSession", effectiveSessionId],
    queryFn: () => api.tutorSessionGet(effectiveSessionId!),
    enabled: isOpen && Boolean(effectiveSessionId),
  });

  const deleteMutation = useDeleteTutorSessionMutation({
    activeSessionId: effectiveSessionId,
    onMutateClearError: () => setDrawerError(null),
    onDeletedActive: () => {
      stream.resetStream();
      setIsNewDraft(true);
      selectSession(null);
    },
    onAfterDelete: () => setConfirmDeleteSession(null),
    onErrorMessage: (msg) => setDrawerError(msg),
  });

  const { resetStream } = stream;
  useEffect(() => {
    if (effectiveSessionId && stream.pendingTurn && stream.pendingTurn.sessionId !== effectiveSessionId) {
      resetStream();
    }
  }, [effectiveSessionId, stream.pendingTurn, resetStream]);

  useEffect(() => {
    resetStream();
    setIsNewDraft(false);
    setDrawerError(null);
    setAddonSkillIds([]);
  }, [scopeKey, resetStream]);

  // Pending creation belongs only to the scope and session that initiated it.
  useEffect(() => {
    return () => {
      creatingSession.current = null;
    };
  }, [scopeKey, selectedSessionId, isOpen]);

  useEffect(() => {
    if (!isOpen) {
      resizeDragRef.current = null;
      setIsResizing(false);
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      if (e.key === "Escape" && !confirmDeleteSession && !memoryModalOpen) {
        closeTutor();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [closeTutor, confirmDeleteSession, isOpen, memoryModalOpen]);

  useEffect(() => {
    if (!isOpen || !isResizing) return;
    const handlePointerMove = (e: PointerEvent) => {
      const drag = resizeDragRef.current;
      if (!drag) return;
      const deltaX = drag.startX - e.clientX;
      setPanelWidth(Math.min(maxWidth, drag.startWidth + deltaX));
    };
    const handlePointerUp = () => {
      resizeDragRef.current = null;
      setIsResizing(false);
    };
    const prevCursor = document.body.style.cursor;
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", handlePointerUp);
    window.addEventListener("pointercancel", handlePointerUp);
    window.addEventListener("blur", handlePointerUp);
    return () => {
      document.body.style.cursor = prevCursor;
      document.body.style.userSelect = prevUserSelect;
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", handlePointerUp);
      window.removeEventListener("pointercancel", handlePointerUp);
      window.removeEventListener("blur", handlePointerUp);
    };
  }, [isOpen, isResizing, maxWidth, setPanelWidth]);

  const handleResizePointerDown = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>) => {
      e.preventDefault();
      resizeDragRef.current = { startX: e.clientX, startWidth: panelWidth };
      setIsResizing(true);
    },
    [panelWidth],
  );

  const handleResizeKeyDown = useCallback(
    (e: ReactKeyboardEvent<HTMLDivElement>) => {
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (panelWidth < maxWidth) setPanelWidth(Math.min(maxWidth, panelWidth + 24));
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        setPanelWidth(panelWidth - 24);
      } else if (e.key === "Home") {
        e.preventDefault();
        resetPanelWidth();
      }
    },
    [maxWidth, panelWidth, resetPanelWidth, setPanelWidth],
  );

  const quickPrompts = useMemo<QuickPromptItem[]>(() => {
    const items: QuickPromptItem[] = [];
    if (context.selectionText) {
      items.push({
        label: t("tutor.quickPrompts.explainSelection"),
        prompt: t("tutor.quickPrompts.explainSelection"),
      });
    }
    if (context.mistakeId) {
      items.push({
        label: t("tutor.quickPrompts.diagnoseMistake"),
        prompt: t("tutor.quickPrompts.diagnoseMistake"),
      });
    }
    if (context.artifactId) {
      items.push({
        label: t("tutor.quickPrompts.explainArtifact"),
        prompt: t("tutor.quickPrompts.explainArtifact"),
      });
    }
    if (context.page && context.materialId) {
      items.push({
        label: t("tutor.quickPrompts.summarizePage"),
        prompt: t("tutor.quickPrompts.summarizePage"),
        targetPage: context.page,
      });
    }
    return items;
  }, [context.artifactId, context.materialId, context.mistakeId, context.page, context.selectionText, t]);

  const selection = useTutorModel(effectiveSessionId, scopeKey, settingsQuery.data?.roles.main);
  const mainModel = selection.model;
  if (!isOpen) return null;
  const activeSession =
    sessionDetailQuery.data?.session ??
    matchingSessions.find((s) => s.id === effectiveSessionId) ??
    null;
  const messages = sessionDetailQuery.data?.messages ?? [];
  const source = [context.label, context.sectionTitle].filter(Boolean).join(" · ");
  const scopeLabel = t(`playground.scopes.${context.scopeType}`);

  async function handleSend(text: string, targetPage?: number, resend?: TutorResendContext) {
    setDrawerError(null);
    let targetSessionId = effectiveSessionId;

    if (!targetSessionId) {
      if (creatingSession.current) return false;
      const request = Symbol();
      creatingSession.current = request;
      const stillCurrent = () => {
        const state = useTutorDrawerStore.getState();
        return (
          creatingSession.current === request &&
          state.isOpen &&
          isSameTutorScope(state.context, context) &&
          !state.selectedSessionId
        );
      };
      try {
        const created = await api.tutorSessionCreate({
          scopeType: context.scopeType,
          scopeId: context.scopeId ?? null,
          materialId: context.materialId ?? null,
          kpId: context.kpId ?? null,
          mistakeId: context.mistakeId ?? null,
          artifactId: context.artifactId ?? null,
        });
        void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
        if (!stillCurrent()) return false;
        targetSessionId = created.id;
        selection.onCreated(created.id);
        setIsNewDraft(false);
        selectSession(created.id);
      } catch (err) {
        if (stillCurrent()) setDrawerError(errorText(err));
        return false;
      } finally {
        if (creatingSession.current === request) creatingSession.current = null;
      }
    }

    const snippetParts: string[] = [];
    if (context.page && context.materialId) {
      snippetParts.push(
        context.sectionTitle
          ? `${t("tutor.pageBadge", { page: context.page })} · ${context.sectionTitle}`
          : t("tutor.pageBadge", { page: context.page }),
      );
    }
    if (!targetPage && context.selectionText?.trim()) {
      snippetParts.push(context.selectionText.trim());
    }
    const combinedSnippet = snippetParts.length > 0 ? snippetParts.join("\n") : null;

    const sent = await stream.sendMessage({
      sessionId: targetSessionId,
      content: text,
      ...(targetPage ? { targetPage } : {}),
      contextSnippet: combinedSnippet,
      ...resend,
      materialId: context.materialId ?? null,
      kpId: context.kpId ?? null,
      mistakeId: context.mistakeId ?? null,
      artifactId: context.artifactId ?? null,
      role: "main",
      providerId: mainModel?.providerId,
      modelId: mainModel?.model,
      smartSkillMode,
      ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
    });
    return Boolean(sent);
  }

  function handleNewChat() {
    selection.resetDraft();
    creatingSession.current = null;
    stream.resetStream();
    setIsNewDraft(true);
    selectSession(null);
    setDrawerError(null);
  }

  function handleSwitchSession(nextId: string) {
    if (!nextId) {
      handleNewChat();
      return;
    }
    creatingSession.current = null;
    stream.resetStream();
    setIsNewDraft(false);
    selectSession(nextId);
  }

  function handleNavigateCitation(resolved: ResolvedChunk) {
    closeTutor();
    navigate(buildCitationReaderUrl(resolved));
  }

  function handleOpenInPlayground() {
    const url = effectiveSessionId
      ? `/playground?sessionId=${encodeURIComponent(effectiveSessionId)}`
      : "/playground";
    closeTutor();
    navigate(url);
  }

  return (
    <aside
      role="complementary"
      aria-label={t("tutor.drawerTitle")}
      data-testid="tutor-drawer"
      data-quick-note-rail
      data-docked="right"
      data-chrome-layout={uiStyle.chromeLayout}
      style={{ width: `${panelWidth}px` }}
      className={cn(
        "relative z-20 @container/tutor flex h-full shrink-0 flex-col overflow-hidden transition-opacity duration-300",
        isFloatingChrome
          ? "ks-glass-chrome rounded-2xl border"
          : "ks-glass-sidebar-right border-l border-border",
        zenPeek && "pointer-events-none select-none opacity-0",
      )}
    >
      <div
        role="separator"
        tabIndex={0}
        aria-orientation="vertical"
        aria-label={t("tutor.resizePanel")}
        aria-valuemin={MIN_TUTOR_PANEL_WIDTH}
        aria-valuemax={maxWidth}
        aria-valuenow={panelWidth}
        title={t("tutor.resizePanel")}
        data-testid="tutor-drawer-resize-handle"
        onPointerDown={handleResizePointerDown}
        onDoubleClick={resetPanelWidth}
        onKeyDown={handleResizeKeyDown}
        className="group absolute inset-y-0 left-0 z-30 w-1.5 cursor-col-resize touch-none outline-none focus-visible:bg-primary/40"
      >
        <span
          className={cn(
            "pointer-events-none absolute inset-y-3 left-0.5 w-0.5 rounded-full transition-colors",
            isResizing ? "bg-primary/70" : "bg-transparent group-hover:bg-primary/45",
          )}
        />
      </div>

      <div className="px-3 pb-0.5 pt-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2 pl-1">
            <h2 className="shrink-0 text-sm font-semibold">{t("tutor.drawerTitle")}</h2>
            <span aria-hidden className="h-3 w-px shrink-0 bg-foreground/15" />
            {context.page && context.materialId ? (
              <span className="shrink-0 text-xs font-medium tabular-nums text-primary-text">
                {t("tutor.pageBadge", { page: context.page })}
              </span>
            ) : source && <span className="shrink-0 text-xs font-medium text-muted-foreground">{scopeLabel}</span>}
            <span className="truncate text-xs text-muted-foreground" title={[scopeLabel, source].filter(Boolean).join(" · ")}>
              {source || scopeLabel}
            </span>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              data-testid="tutor-memory-trigger-btn"
              title={t("agentMemory.triggerBtn")}
              onClick={() => setMemoryModalOpen(true)}
            >
              <Brain className="size-3.5" />
              <span className="sr-only">{t("agentMemory.triggerBtn")}</span>
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              data-testid="tutor-open-playground-btn"
              title={t("tutor.openInPlayground")}
              onClick={handleOpenInPlayground}
            >
              <Expand className="size-3.5" />
              <span className="sr-only">{t("tutor.openInPlayground")}</span>
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              aria-label={t("common.close")}
              title={t("tutor.collapsePanel")}
              onClick={closeTutor}
            >
              <PanelRightClose className="size-4" />
            </Button>
          </div>
        </div>
      </div>

      <div className="flex items-center gap-1 border-b border-foreground/8 px-2.5 pb-2 pt-0.5">
        <div className="relative mr-auto flex min-w-0 items-center rounded-lg hover:bg-foreground/5 focus-within:ring-1 focus-within:ring-ring">
          <ChevronDown aria-hidden className="pointer-events-none absolute right-1.5 size-3.5 text-muted-foreground" />
          <select
            aria-label={t("tutor.sessionSelect")}
            title={activeSession?.title ?? t("tutor.sessionSelect")}
            data-testid="tutor-session-select"
            className="h-8 min-w-0 max-w-full cursor-pointer appearance-none truncate bg-transparent pr-6 pl-1.5 text-[13px] font-medium outline-none [field-sizing:content]"
            value={effectiveSessionId ?? ""}
            onChange={(e) => handleSwitchSession(e.target.value)}
          >
            <option value="">{t("tutor.newSession")}</option>
            {matchingSessions.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
              </option>
            ))}
          </select>
        </div>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          className="size-7 text-muted-foreground hover:text-foreground"
          data-testid="tutor-new-session-btn"
          aria-label={t("tutor.newSession")}
          title={t("tutor.newSession")}
          onClick={handleNewChat}
        >
          <SquarePen className="size-3.5" />
        </Button>
        {activeSession && <TutorSessionRename key={activeSession.id} session={activeSession} />}
        {activeSession && (
          <Button
            type="button"
            variant="destructiveGhost"
            size="icon"
            className="size-7"
            title={t("tutor.deleteSession")}
            aria-label={t("tutor.deleteSession")}
            data-testid="tutor-delete-session-btn"
            disabled={stream.isStreaming}
            onClick={() => setConfirmDeleteSession(activeSession)}
          >
            <Trash2 className="size-3.5" />
          </Button>
        )}
      </div>

      {context.selectionText && (
        <div
          data-testid="tutor-context-snippet"
          className="mx-4 mt-3 flex items-start justify-between gap-2 border-l-2 border-foreground/20 pl-3 text-xs"
        >
          <div className="flex min-w-0 items-start gap-2">
            <Quote className="mt-0.5 size-3.5 shrink-0 text-primary" />
            <div className="min-w-0">
              <div className="font-medium text-foreground">{t("tutor.selectionLabel")}</div>
              <p className="line-clamp-2 text-muted-foreground [overflow-wrap:anywhere]">{context.selectionText}</p>
            </div>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("tutor.clearSelection")}
            title={t("tutor.clearSelection")}
            onClick={() => setContext({ ...context, selectionText: null })}
          >
            <X className="size-3.5" />
          </Button>
        </div>
      )}

      {drawerError && (
        <div
          role="alert"
          className="border-b border-destructive/40 bg-destructive/10 px-4 py-2 text-xs text-destructive"
        >
          {drawerError}
        </div>
      )}

      <TutorChatPane
        key={scopeKey}
        sessionId={effectiveSessionId}
        messages={messages}
        pendingTurn={stream.pendingTurn}
        streamError={stream.streamError}
        onReset={stream.resetStream}
        isStreaming={stream.isStreaming}
        lastUsage={stream.lastUsage}
        hasModel={Boolean(mainModel)}
        modelLabel={mainModel?.model ?? null}
        modelProviderId={mainModel?.providerId}
        modelPinned={selection.pinned}
        onModelChange={selection.choose}
        emptyDesc={context.scopeType === "global" ? t("tutor.globalDesc") : undefined}
        quickPrompts={quickPrompts}
        smartSkillMode={smartSkillMode}
        onSmartSkillModeChange={setSmartSkillMode}
        draftPrompt={draftPrompt}
        onDraftPromptConsumed={() => setDraftPrompt("")}
        onBeforeNavigateArtifact={closeTutor}
        onSend={handleSend}
        onCancel={stream.cancelStream}
        onNavigateCitation={handleNavigateCitation}
        onBeforeNavigateSettings={closeTutor}
        skills={{
          scopeKind: toAddonSelectorScopeKind(context.scopeType),
          selectedIds: addonSkillIds,
          onChange: setAddonSkillIds,
        }}
      />

      <ConfirmModal
        isOpen={Boolean(confirmDeleteSession)}
        title={t("tutor.deleteSession")}
        description={t("tutor.deleteSessionConfirm", {
          title: confirmDeleteSession?.title ?? "",
        })}
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeleteSession(null)}
        onConfirm={() => {
          if (confirmDeleteSession) {
            deleteMutation.mutate(confirmDeleteSession.id);
          }
        }}
      />

      {createPortal(
        <AgentMemoryModal
          isOpen={memoryModalOpen}
          onClose={() => setMemoryModalOpen(false)}
          defaultScopeKind={context.scopeType === "course" ? "course" : "global"}
          defaultScopeId={context.scopeId ?? null}
          scopeTitle={context.label ?? null}
        />,
        document.body,
      )}
    </aside>
  );
}
