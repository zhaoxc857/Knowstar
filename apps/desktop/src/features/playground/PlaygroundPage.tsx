import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink, PanelLeft } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { SessionSidebar } from "./SessionSidebar";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import { useSettings } from "@/app/useSettings";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { TutorChatPane, type TutorResendContext } from "@/features/tutor/TutorChatPane";
import { useTutorModel } from "@/features/tutor/useTutorModel";
import {
  toAddonSelectorScopeKind,
  useDeleteTutorSessionMutation,
  useSmartSkillModeSync,
} from "@/features/tutor/tutorSessionHelpers";
import { useTutorStream } from "@/features/tutor/useTutorStream";
import type { LearningAgentId } from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ModelRole,
  type ResolvedChunk,
  type TutorScopeType,
  type TutorSession,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

const ROLES: ModelRole[] = ["main", "reasoner", "vision", "fast"];
const PLAYGROUND_SCOPES: readonly ("global" | "course" | "plan" | "material")[] = [
  "global",
  "course",
  "plan",
  "material",
] as const;

function isDraftableScope(
  sc: TutorScopeType,
): sc is "global" | "course" | "plan" | "material" {
  return sc === "global" || sc === "course" || sc === "plan" || sc === "material";
}

const selectClass = "h-8 min-w-0 max-w-full cursor-pointer rounded-lg bg-transparent px-1.5 text-[13px] hover:bg-foreground/5 focus-visible:outline-2 focus-visible:outline-ring [field-sizing:content]";

export function PlaygroundPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const errorText = useErrorText();
  const { settings } = useSettings();

  const sessionIdParam = searchParams.get("sessionId")?.trim() || null;

  const [role, setRole] = useState<ModelRole>("main");
  const [draftScopeType, setDraftScopeType] = useState<
    "global" | "course" | "plan" | "material"
  >("global");
  const [draftScopeTargetId, setDraftScopeTargetId] = useState<string>("");
  const [confirmDeleteSession, setConfirmDeleteSession] = useState<TutorSession | null>(null);
  const [pageError, setPageError] = useState<string | null>(null);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const { smartSkillMode, setSmartSkillMode } = useSmartSkillModeSync();
  const [activeCoach, setActiveCoach] = useState<LearningAgentId | null>(null);

  const workspace = useRef<HTMLDivElement>(null);
  const [compact, setCompact] = useState(false);
  const [showHistory, setShowHistory] = useState(true);
  const [overlayOpen, setOverlayOpen] = useState(false);
  const historyOpen = compact ? overlayOpen : showHistory;
  useEffect(() => {
    if (!workspace.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      const narrow = entry.contentRect.width < 720;
      setCompact(narrow);
      if (!narrow) setOverlayOpen(false);
    });
    observer.observe(workspace.current);
    return () => observer.disconnect();
  }, []);

  const stream = useTutorStream();
  const { resetStream } = stream;
  useEffect(() => {
    if (sessionIdParam && stream.pendingTurn && stream.pendingTurn.sessionId !== sessionIdParam) {
      resetStream();
    }
  }, [sessionIdParam, stream.pendingTurn, resetStream]);

  const sessionsQuery = useQuery({
    queryKey: ["tutorSessions"],
    queryFn: async () => (await api.tutorSessionList()) ?? [],
  });

  const sessionDetailQuery = useQuery({
    queryKey: ["tutorSession", sessionIdParam],
    queryFn: () => api.tutorSessionGet(sessionIdParam!),
    enabled: Boolean(sessionIdParam),
  });

  const sessions = sessionsQuery.data ?? [];
  const messages = sessionDetailQuery.data?.messages ?? [];
  const activeSession =
    sessionDetailQuery.data?.session ??
    sessions.find((s) => s.id === sessionIdParam) ??
    null;

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: draftScopeType === "course" || activeSession?.scopeType === "course",
  });

  const plansQuery = useQuery({
    queryKey: ["plans"],
    queryFn: async () => (await api.planList()) ?? [],
    enabled: draftScopeType === "plan" || activeSession?.scopeType === "plan",
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", { scope: "playground" }],
    queryFn: async () => (await api.materialList({})) ?? [],
    enabled: draftScopeType === "material" || activeSession?.scopeType === "material",
  });

  const deleteMutation = useDeleteTutorSessionMutation({
    activeSessionId: sessionIdParam,
    onMutateClearError: () => setPageError(null),
    onDeletedActive: () => {
      stream.resetStream();
      setSearchParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          next.delete("sessionId");
          return next;
        },
        { replace: true },
      );
    },
    onAfterDelete: () => setConfirmDeleteSession(null),
    onErrorMessage: (msg) => setPageError(msg),
  });

  const detailError =
    sessionIdParam && sessionDetailQuery.error ? errorText(sessionDetailQuery.error) : null;
  const displayError = pageError ?? detailError;

  // Sync draft scope controls when selecting an existing session
  useEffect(() => {
    if (!activeSession) return;
    if (
      activeSession.scopeType === "global" ||
      activeSession.scopeType === "course" ||
      activeSession.scopeType === "plan" ||
      activeSession.scopeType === "material"
    ) {
      setDraftScopeType(activeSession.scopeType);
      setDraftScopeTargetId(
        activeSession.scopeType === "material"
          ? (activeSession.scopeId ?? activeSession.materialId ?? "")
          : (activeSession.scopeId ?? ""),
      );
    }
  }, [activeSession]);

  const displayedScopeType: TutorScopeType = activeSession
    ? activeSession.scopeType
    : draftScopeType;

  const targetOptions = useMemo(() => {
    if (displayedScopeType === "course") {
      return (coursesQuery.data ?? []).map((c) => ({ id: c.id, label: c.title }));
    }
    if (displayedScopeType === "plan") {
      return (plansQuery.data ?? []).map((p) => ({ id: p.id, label: p.title }));
    }
    if (displayedScopeType === "material") {
      return (materialsQuery.data ?? []).map((m) => ({ id: m.id, label: m.title }));
    }
    return [];
  }, [coursesQuery.data, displayedScopeType, materialsQuery.data, plansQuery.data]);

  const effectiveTargetId = useMemo(() => {
    if (!isDraftableScope(displayedScopeType) || displayedScopeType === "global") {
      return null;
    }
    if (activeSession && activeSession.scopeType === displayedScopeType) {
      const sessionTarget =
        displayedScopeType === "material"
          ? (activeSession.scopeId ?? activeSession.materialId)
          : activeSession.scopeId;
      if (sessionTarget) return sessionTarget;
    }
    if (draftScopeTargetId && targetOptions.some((o) => o.id === draftScopeTargetId)) {
      return draftScopeTargetId;
    }
    return targetOptions[0]?.id ?? null;
  }, [activeSession, displayedScopeType, draftScopeTargetId, targetOptions]);

  const activeScopeDetailLabel = useMemo(() => {
    if (!activeSession || isDraftableScope(activeSession.scopeType)) return null;
    return (
      activeSession.title?.trim() ||
      activeSession.scopeId ||
      activeSession.kpId ||
      activeSession.mistakeId ||
      activeSession.artifactId ||
      activeSession.materialId ||
      null
    );
  }, [activeSession]);

  const effectiveScopeKey = activeSession
    ? `${activeSession.scopeType}:${activeSession.scopeId ?? activeSession.materialId ?? activeSession.kpId ?? activeSession.mistakeId ?? activeSession.artifactId ?? ""}`
    : `${draftScopeType}:${effectiveTargetId ?? ""}`;
  const prevScopeKeyRef = useRef(effectiveScopeKey);
  const selection = useTutorModel(sessionIdParam, effectiveScopeKey, settings?.roles[role]);
  const modelRef = selection.model;
  useEffect(() => {
    if (prevScopeKeyRef.current !== effectiveScopeKey) {
      prevScopeKeyRef.current = effectiveScopeKey;
      setAddonSkillIds([]);
    }
  }, [effectiveScopeKey]);

  const pendingCreation = useRef<symbol | null>(null);
  useEffect(() => {
    return () => {
      pendingCreation.current = null;
    };
  }, [effectiveScopeKey, sessionIdParam]);

  function selectSession(sessionId: string | null) {
    setOverlayOpen(false);
    selection.resetDraft();
    pendingCreation.current = null;
    stream.resetStream();
    setPageError(null);
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        if (sessionId) {
          next.set("sessionId", sessionId);
        } else {
          next.delete("sessionId");
        }
        return next;
      },
      { replace: true },
    );
  }

  function handleScopeTypeChange(nextScope: "global" | "course" | "plan" | "material") {
    setAddonSkillIds([]);
    setDraftScopeType(nextScope);
    setDraftScopeTargetId("");
    if (sessionIdParam) {
      selectSession(null);
    }
  }

  function handleScopeTargetChange(nextTargetId: string) {
    setAddonSkillIds([]);
    setDraftScopeTargetId(nextTargetId);
    if (sessionIdParam) {
      selectSession(null);
    }
  }

  async function handleSend(text: string, targetPage?: number, resend?: TutorResendContext) {
    if (!modelRef) return false;
    setPageError(null);

    let targetSessionId = sessionIdParam;
    if (!targetSessionId) {
      const scopeType: TutorScopeType = draftScopeType;
      const scopeId = scopeType === "global" ? null : effectiveTargetId;
      if (scopeType !== "global" && !scopeId) {
        setPageError(t("playground.scopeTargetPlaceholder"));
        return false;
      }
      const request = Symbol();
      pendingCreation.current = request;
      try {
        const created = await api.tutorSessionCreate({
          scopeType,
          scopeId,
          materialId: scopeType === "material" ? scopeId : null,
          providerId: modelRef.providerId,
          modelId: modelRef.model,
        });
        void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
        if (pendingCreation.current !== request) return false;
        targetSessionId = created.id;
        selection.onCreated(created.id);
        setSearchParams(
          (prev) => {
            const next = new URLSearchParams(prev);
            next.set("sessionId", created.id);
            return next;
          },
          { replace: true },
        );
      } catch (err) {
        if (pendingCreation.current === request) setPageError(errorText(err));
        return false;
      } finally {
        if (pendingCreation.current === request) pendingCreation.current = null;
      }
    }

    const sent = await stream.sendMessage({
      sessionId: targetSessionId,
      content: text,
      ...(targetPage ? { targetPage } : {}),
      ...resend,
      role,
      providerId: modelRef.providerId,
      modelId: modelRef.model,
      smartSkillMode,
      ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
    });
    return Boolean(sent);
  }

  function handleNavigateCitation(resolved: ResolvedChunk) {
    navigate(buildCitationReaderUrl(resolved));
  }

  const coachScopeKind = activeSession ? activeSession.scopeType : draftScopeType;
  const coachScopeId = activeSession
    ? (activeSession.scopeId ??
      activeSession.materialId ??
      activeSession.kpId ??
      activeSession.mistakeId ??
      null)
    : draftScopeType === "global"
      ? null
      : effectiveTargetId;
  const coachContextLabel =
    activeScopeDetailLabel ??
    (effectiveTargetId
      ? (targetOptions.find((opt) => opt.id === effectiveTargetId)?.label ?? null)
      : null);

  const contextJumpPath = useMemo(() => {
    if (displayedScopeType === "course" && effectiveTargetId) {
      return `/courses/${effectiveTargetId}`;
    }
    if (displayedScopeType === "plan" && effectiveTargetId) {
      return `/plans/${effectiveTargetId}`;
    }
    if (displayedScopeType === "material" && effectiveTargetId) {
      return `/reader/${effectiveTargetId}`;
    }
    return "/courses";
  }, [displayedScopeType, effectiveTargetId]);

  const hasSpecificContext = contextJumpPath !== "/courses";

  return (
    <div ref={workspace} className="@container/chat relative flex h-full min-h-0 overflow-hidden">
      {compact && overlayOpen && (
        <div aria-hidden className="absolute inset-0 z-10 bg-black/15" onClick={() => setOverlayOpen(false)} />
      )}
      {historyOpen && (
        <SessionSidebar
          sessions={sessions}
          activeId={sessionIdParam}
          streaming={stream.isStreaming}
          onSelect={selectSession}
          onDelete={setConfirmDeleteSession}
          onCoach={setActiveCoach}
          onDismiss={compact ? () => setOverlayOpen(false) : undefined}
        />
      )}
      <div className="flex min-w-0 flex-1 flex-col" inert={compact && overlayOpen}>
        <div className="flex flex-wrap items-center gap-1 px-3 py-2">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("playground.sessionsTitle")}
            title={t("playground.sessionsTitle")}
            aria-expanded={historyOpen}
            onClick={() => compact ? setOverlayOpen(!overlayOpen) : setShowHistory(!showHistory)}
            className="size-8 text-muted-foreground"
          >
            <PanelLeft />
          </Button>
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
            <select
              aria-label={t("playground.scopeLabel")}
              data-testid="playground-scope-type"
              title={t("playground.scopeLabel")}
              className={selectClass}
              value={displayedScopeType}
              onChange={(e) => {
                const val = e.target.value;
                if (
                  val === "global" ||
                  val === "course" ||
                  val === "plan" ||
                  val === "material"
                ) {
                  handleScopeTypeChange(val);
                }
              }}
            >
              {!isDraftableScope(displayedScopeType) && (
                <option value={displayedScopeType}>
                  {t(`playground.scopes.${displayedScopeType}`)}
                </option>
              )}
              {PLAYGROUND_SCOPES.map((sc) => (
                <option key={sc} value={sc}>
                  {t(`playground.scopes.${sc}`)}
                </option>
              ))}
            </select>

            {isDraftableScope(displayedScopeType) && displayedScopeType !== "global" && (
              <select
                aria-label={t("playground.scopeTargetPlaceholder")}
                data-testid="playground-scope-target"
                className={cn(selectClass, "max-w-52 truncate")}
                title={coachContextLabel ?? undefined}
                value={effectiveTargetId ?? ""}
                onChange={(e) => handleScopeTargetChange(e.target.value)}
              >
                {effectiveTargetId &&
                  !targetOptions.some((opt) => opt.id === effectiveTargetId) && (
                    <option value={effectiveTargetId}>
                      {activeSession?.title || effectiveTargetId}
                    </option>
                  )}
                {targetOptions.length === 0 && !effectiveTargetId ? (
                  <option value="">{t("playground.scopeTargetPlaceholder")}</option>
                ) : (
                  targetOptions.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))
                )}
              </select>
            )}

            {!isDraftableScope(displayedScopeType) && activeScopeDetailLabel && (
              <span
                data-testid="playground-session-scope-detail"
                className="max-w-52 truncate text-sm text-foreground"
                title={activeScopeDetailLabel}
              >
                {activeScopeDetailLabel}
              </span>
            )}

            <span className="ml-1 h-4 w-px bg-border" aria-hidden />
            <select
              aria-label={t("playground.role")}
              className={selectClass}
              title={t("playground.role")}
              value={role}
              onChange={(e) => {
                selection.choose(null);
                setRole(e.target.value as ModelRole);
              }}
            >
              {ROLES.map((r) => (
                <option key={r} value={r}>
                  {t(`settings.models.role.${r}`)}
                </option>
              ))}
            </select>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="playground-coaches-context-jump"
            onClick={() => navigate(contextJumpPath)}
            className="ml-auto gap-1.5 px-2 text-xs text-muted-foreground"
            title={t(hasSpecificContext ? "playground.coaches.openContext" : "playground.coaches.browseCourses")}
          >
            <ExternalLink />
            <span className="@max-[860px]/chat:sr-only">
              {t(hasSpecificContext ? "playground.coaches.openContext" : "playground.coaches.browseCourses")}
            </span>
          </Button>
        </div>
        {displayError && (
          <div role="alert" data-testid="playground-error-banner" className="px-5 py-2 text-sm text-destructive">
            {displayError}
          </div>
        )}
        <TutorChatPane
          className="ks-chat-main overflow-hidden"
          emptyTitle={t("playground.title")}
          sessionId={sessionIdParam}
          messages={messages}
          pendingTurn={stream.pendingTurn}
          streamError={stream.streamError}
          onReset={stream.resetStream}
          isStreaming={stream.isStreaming}
          lastUsage={stream.lastUsage}
          hasModel={Boolean(modelRef)}
          modelLabel={modelRef?.model ?? null}
          modelProviderId={modelRef?.providerId}
          modelPinned={selection.pinned}
          onModelChange={selection.choose}
          placeholder={t("playground.placeholder")}
          emptyDesc={displayedScopeType === "global" ? t("tutor.globalDesc") : undefined}
          smartSkillMode={smartSkillMode}
          onSmartSkillModeChange={setSmartSkillMode}
          onSend={handleSend}
          onCancel={stream.cancelStream}
          onNavigateCitation={handleNavigateCitation}
          skills={{
            scopeKind: toAddonSelectorScopeKind(displayedScopeType),
            selectedIds: addonSkillIds,
            onChange: setAddonSkillIds,
          }}
        />
      </div>

      <SpecializedAgentModal
        isOpen={Boolean(activeCoach)}
        onClose={() => setActiveCoach(null)}
        agentId={activeCoach ?? "socratic-coach"}
        title={coachContextLabel}
        scopeKind={coachScopeKind}
        scopeId={coachScopeId}
        kpId={activeSession?.kpId ?? null}
        mistakeId={activeSession?.mistakeId ?? null}
        onCompleted={() => {
          void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
        }}
      />

      <ConfirmModal
        isOpen={Boolean(confirmDeleteSession)}
        title={t("common.delete")}
        description={t("playground.deleteSessionConfirm", {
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
    </div>
  );
}
