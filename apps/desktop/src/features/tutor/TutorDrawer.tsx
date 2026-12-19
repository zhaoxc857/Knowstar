import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Brain, ExternalLink, MessageSquarePlus, Quote, Sparkles, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { ConfirmModal } from "@/components/ConfirmModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import type { AgentMemoryScope } from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import { api, type ResolvedChunk, type TutorSession } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { AgentMemoryModal } from "@/components/AgentMemoryModal";
import { TutorChatPane, type QuickPromptItem } from "./TutorChatPane";
import { useTutorStream } from "./useTutorStream";

const SMART_SKILL_STORAGE_KEY = "knowstar.smartSkillMode";

function loadSmartSkillMode(): boolean {
  try {
    return (
      typeof window !== "undefined" &&
      window.localStorage?.getItem(SMART_SKILL_STORAGE_KEY) === "true"
    );
  } catch {
    return false;
  }
}

function persistSmartSkillMode(enabled: boolean): void {
  try {
    if (typeof window !== "undefined") {
      window.localStorage?.setItem(SMART_SKILL_STORAGE_KEY, enabled ? "true" : "false");
    }
  } catch {
    // Ignore storage access errors
  }
}

export function TutorDrawer() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const errorText = useErrorText();

  const {
    isOpen,
    context,
    selectedSessionId,
    draftPrompt,
    closeTutor,
    setContext,
    selectSession,
    setDraftPrompt,
  } = useTutorDrawerStore();

  const [isNewDraft, setIsNewDraft] = useState(false);
  const [confirmDeleteSession, setConfirmDeleteSession] = useState<TutorSession | null>(null);
  const [memoryModalOpen, setMemoryModalOpen] = useState(false);
  const [drawerError, setDrawerError] = useState<string | null>(null);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [smartSkillMode, setSmartSkillMode] = useState<boolean>(loadSmartSkillMode);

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
        context.scopeType !== "paper" &&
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

  const sessionDetailQuery = useQuery({
    queryKey: ["tutorSession", effectiveSessionId],
    queryFn: () => api.tutorSessionGet(effectiveSessionId!),
    enabled: isOpen && Boolean(effectiveSessionId),
  });

  const deleteMutation = useMutation({
    mutationFn: (sessionId: string) => api.tutorSessionDelete(sessionId),
    onMutate: () => setDrawerError(null),
    onSuccess: async (_void, deletedId) => {
      if (effectiveSessionId === deletedId) {
        stream.resetStream();
        selectSession(null);
      }
      await qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      qc.removeQueries({ queryKey: ["tutorSession", deletedId] });
      setConfirmDeleteSession(null);
    },
    onError: (err) => setDrawerError(errorText(err)),
  });

  const { resetStream } = stream;

  // Reset new-draft flag, clear residual addon skills, and isolate active stream whenever scope/entity context changes externally
  useEffect(() => {
    resetStream();
    setIsNewDraft(false);
    setDrawerError(null);
    setAddonSkillIds([]);
  }, [
    context.scopeType,
    context.scopeId,
    context.materialId,
    context.kpId,
    context.mistakeId,
    context.artifactId,
    resetStream,
  ]);

  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !confirmDeleteSession && !memoryModalOpen) {
        closeTutor();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [closeTutor, confirmDeleteSession, isOpen, memoryModalOpen]);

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
      });
    }
    return items;
  }, [context.artifactId, context.materialId, context.mistakeId, context.page, context.selectionText, t]);

  useEffect(() => {
    if (isOpen) {
      setSmartSkillMode(loadSmartSkillMode());
    }
  }, [isOpen]);

  const handleSmartSkillModeChange = (enabled: boolean) => {
    setSmartSkillMode(enabled);
    persistSmartSkillMode(enabled);
  };

  if (!isOpen) return null;

  const mainModel = settingsQuery.data?.roles.main;
  const activeSession =
    sessionDetailQuery.data?.session ??
    matchingSessions.find((s) => s.id === effectiveSessionId) ??
    null;
  const messages = sessionDetailQuery.data?.messages ?? [];

  async function handleSend(text: string) {
    setDrawerError(null);
    let targetSessionId = effectiveSessionId;

    if (!targetSessionId) {
      try {
        const created = await api.tutorSessionCreate({
          scopeType: context.scopeType,
          scopeId: context.scopeId ?? null,
          materialId: context.materialId ?? null,
          kpId: context.kpId ?? null,
          mistakeId: context.mistakeId ?? null,
          artifactId: context.artifactId ?? null,
        });
        targetSessionId = created.id;
        setIsNewDraft(false);
        selectSession(created.id);
        void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      } catch (err) {
        setDrawerError(errorText(err));
        return;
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
    if (context.selectionText?.trim()) {
      snippetParts.push(context.selectionText.trim());
    }
    const combinedSnippet = snippetParts.length > 0 ? snippetParts.join("\n") : null;

    await stream.sendMessage({
      sessionId: targetSessionId,
      content: text,
      contextSnippet: combinedSnippet,
      materialId: context.materialId ?? null,
      kpId: context.kpId ?? null,
      mistakeId: context.mistakeId ?? null,
      artifactId: context.artifactId ?? null,
      role: "main",
      smartSkillMode,
      ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
    });
  }

  function handleNewChat() {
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
    <div
      className="ks-glass-backdrop fixed inset-0 z-50 flex justify-end overflow-hidden"
      data-testid="tutor-drawer-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !confirmDeleteSession) {
          closeTutor();
        }
      }}
    >
      <aside
        role="dialog"
        aria-modal="true"
        aria-label={t("tutor.drawerTitle")}
        data-testid="tutor-drawer"
        className="ks-glass-dense flex h-full w-full max-w-2xl min-w-0 flex-col overflow-hidden border-l border-border"
      >
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0 space-y-1.5">
            <div className="flex items-center gap-2">
              <Sparkles className="size-4 text-primary" />
              <h2 className="text-base font-semibold">{t("tutor.drawerTitle")}</h2>
              <Badge className="bg-muted">{t(`playground.scopes.${context.scopeType}`)}</Badge>
              {context.page && context.materialId && (
                <Badge className="border-primary/40 bg-primary/10 text-primary">
                  {t("tutor.pageBadge", { page: context.page })}
                </Badge>
              )}
            </div>
            {(context.label || context.sectionTitle) && (
              <p className="truncate text-xs text-muted-foreground">
                {[context.label, context.sectionTitle].filter(Boolean).join(" · ")}
              </p>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="tutor-memory-trigger-btn"
              onClick={() => setMemoryModalOpen(true)}
            >
              <Brain className="size-3.5 text-primary" />
              {t("agentMemory.triggerBtn")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="tutor-open-playground-btn"
              onClick={handleOpenInPlayground}
            >
              <ExternalLink className="size-3.5" />
              {t("tutor.openInPlayground")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("common.close")}
              onClick={closeTutor}
            >
              <X className="size-4" />
            </Button>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-b border-border bg-muted/30 px-4 py-2">
          <Select
            aria-label={t("tutor.sessionSelect")}
            data-testid="tutor-session-select"
            className="h-8 flex-1 text-xs"
            value={effectiveSessionId ?? ""}
            onChange={(e) => handleSwitchSession(e.target.value)}
          >
            <option value="">{t("tutor.newSession")}</option>
            {matchingSessions.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
              </option>
            ))}
          </Select>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="tutor-new-session-btn"
            onClick={handleNewChat}
          >
            <MessageSquarePlus className="size-3.5" />
            {t("tutor.newSession")}
          </Button>
          {activeSession && (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              title={t("tutor.deleteSession")}
              aria-label={t("tutor.deleteSession")}
              data-testid="tutor-delete-session-btn"
              onClick={() => setConfirmDeleteSession(activeSession)}
            >
              <Trash2 className="size-4 text-destructive" />
            </Button>
          )}
        </div>

        {context.selectionText && (
          <div
            data-testid="tutor-context-snippet"
            className="flex items-start justify-between gap-2 border-b border-border bg-primary/5 px-4 py-2 text-xs"
          >
            <div className="flex min-w-0 items-start gap-2">
              <Quote className="mt-0.5 size-3.5 shrink-0 text-primary" />
              <div className="min-w-0">
                <div className="font-medium text-foreground">{t("tutor.selectionLabel")}</div>
                <p className="line-clamp-2 text-muted-foreground">{context.selectionText}</p>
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
          sessionId={effectiveSessionId}
          messages={messages}
          pendingTurn={stream.pendingTurn}
          isStreaming={stream.isStreaming}
          lastUsage={stream.lastUsage}
          hasModel={Boolean(mainModel)}
          modelLabel={mainModel?.model ?? null}
          quickPrompts={quickPrompts}
          smartSkillMode={smartSkillMode}
          onSmartSkillModeChange={handleSmartSkillModeChange}
          draftPrompt={draftPrompt}
          onDraftPromptConsumed={() => setDraftPrompt("")}
          onBeforeNavigateArtifact={closeTutor}
          onSend={handleSend}
          onCancel={stream.cancelStream}
          onNavigateCitation={handleNavigateCitation}
          onBeforeNavigateSettings={closeTutor}
          composerExtra={
            <SkillAddonSelector
              stage="tutor"
              scopeKind={
                context.scopeType === "course" ||
                context.scopeType === "plan" ||
                context.scopeType === "material" ||
                context.scopeType === "paper" ||
                context.scopeType === "research_project"
                  ? context.scopeType
                  : undefined
              }
              selectedIds={addonSkillIds}
              onChange={setAddonSkillIds}
              compact
            />
          }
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

        <AgentMemoryModal
          isOpen={memoryModalOpen}
          onClose={() => setMemoryModalOpen(false)}
          defaultScopeKind={
            (context.scopeType === "course" || context.scopeType === "research_project"
              ? context.scopeType
              : "global") as AgentMemoryScope
          }
          defaultScopeId={context.scopeId ?? null}
          scopeTitle={context.label ?? null}
        />
      </aside>
    </div>
  );
}
