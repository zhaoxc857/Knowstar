import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Brain,
  ExternalLink,
  GraduationCap,
  MessageSquarePlus,
  Sparkles,
  Stethoscope,
  Trash2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";
import { buildCitationReaderUrl } from "@/components/CitationLink";
import { PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { Button } from "@/components/ui/button";
import { Badge, Card } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { useSettings } from "@/app/useSettings";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { TutorChatPane } from "@/features/tutor/TutorChatPane";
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
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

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

const SMART_SKILL_STORAGE_KEY = "knowstar.smartSkillMode";
const SMART_SKILL_EVENT = "knowstar:smart-skill-mode";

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
      window.dispatchEvent(new CustomEvent(SMART_SKILL_EVENT, { detail: enabled }));
    }
  } catch {
    // Ignore storage access errors
  }
}

const COACH_LAUNCHERS: ReadonlyArray<{
  id: LearningAgentId;
  titleKey: `playground.coaches.${"socraticTitle" | "feynmanTitle" | "diagnosticianTitle"}`;
  hintKey: `playground.coaches.${"socraticHint" | "feynmanHint" | "diagnosticianHint"}`;
  icon: typeof Sparkles;
  accentClass: string;
}> = [
  {
    id: "socratic-coach",
    titleKey: "playground.coaches.socraticTitle",
    hintKey: "playground.coaches.socraticHint",
    icon: Sparkles,
    accentClass: "text-amber-600 dark:text-amber-400",
  },
  {
    id: "feynman-examiner",
    titleKey: "playground.coaches.feynmanTitle",
    hintKey: "playground.coaches.feynmanHint",
    icon: Brain,
    accentClass: "text-emerald-600 dark:text-emerald-400",
  },
  {
    id: "misconception-diagnostician",
    titleKey: "playground.coaches.diagnosticianTitle",
    hintKey: "playground.coaches.diagnosticianHint",
    icon: Stethoscope,
    accentClass: "text-rose-600 dark:text-rose-400",
  },
] as const;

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
  const [smartSkillMode, setSmartSkillMode] = useState<boolean>(loadSmartSkillMode);
  const [activeCoach, setActiveCoach] = useState<LearningAgentId | null>(null);
  const tutorDrawerOpen = useTutorDrawerStore((s) => s.isOpen);

  useEffect(() => {
    setSmartSkillMode(loadSmartSkillMode());
  }, [tutorDrawerOpen]);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const syncFromStorage = () => {
      setSmartSkillMode(loadSmartSkillMode());
    };
    const handleStorage = (e: StorageEvent) => {
      if (e.key === null || e.key === SMART_SKILL_STORAGE_KEY) {
        syncFromStorage();
      }
    };
    window.addEventListener("storage", handleStorage);
    window.addEventListener("focus", syncFromStorage);
    window.addEventListener(SMART_SKILL_EVENT, syncFromStorage);
    return () => {
      window.removeEventListener("storage", handleStorage);
      window.removeEventListener("focus", syncFromStorage);
      window.removeEventListener(SMART_SKILL_EVENT, syncFromStorage);
    };
  }, []);

  const handleSmartSkillModeChange = (enabled: boolean) => {
    setSmartSkillMode(enabled);
    persistSmartSkillMode(enabled);
  };

  const stream = useTutorStream();
  const modelRef = settings?.roles[role];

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
    enabled:
      draftScopeType === "material" ||
      activeSession?.scopeType === "material" ||
      activeSession?.scopeType === "paper",
  });

  const researchProjectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
    enabled: activeSession?.scopeType === "research_project",
  });

  const deleteMutation = useMutation({
    mutationFn: (sessionId: string) => api.tutorSessionDelete(sessionId),
    onMutate: () => setPageError(null),
    onSuccess: async (_void, deletedId) => {
      if (sessionIdParam === deletedId) {
        stream.resetStream();
        setSearchParams(
          (prev) => {
            const next = new URLSearchParams(prev);
            next.delete("sessionId");
            return next;
          },
          { replace: true },
        );
      }
      await qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      qc.removeQueries({ queryKey: ["tutorSession", deletedId] });
      setConfirmDeleteSession(null);
    },
    onError: (err) => setPageError(errorText(err)),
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
    if (activeSession.scopeType === "research_project" && activeSession.scopeId) {
      const proj = (researchProjectsQuery.data ?? []).find(
        (p) => p.id === activeSession.scopeId,
      );
      if (proj) return proj.title;
    }
    if (activeSession.scopeType === "paper") {
      const matId = activeSession.materialId ?? activeSession.scopeId;
      const mat = matId
        ? (materialsQuery.data ?? []).find((m) => m.id === matId)
        : undefined;
      if (mat) return mat.title;
    }
    return (
      activeSession.title?.trim() ||
      activeSession.scopeId ||
      activeSession.kpId ||
      activeSession.mistakeId ||
      activeSession.artifactId ||
      activeSession.materialId ||
      null
    );
  }, [activeSession, materialsQuery.data, researchProjectsQuery.data]);

  const effectiveScopeKey = activeSession
    ? `${activeSession.scopeType}:${activeSession.scopeId ?? activeSession.materialId ?? activeSession.kpId ?? activeSession.mistakeId ?? activeSession.artifactId ?? ""}`
    : `${draftScopeType}:${effectiveTargetId ?? ""}`;
  const prevScopeKeyRef = useRef(effectiveScopeKey);
  useEffect(() => {
    if (prevScopeKeyRef.current !== effectiveScopeKey) {
      prevScopeKeyRef.current = effectiveScopeKey;
      setAddonSkillIds([]);
    }
  }, [effectiveScopeKey]);

  function selectSession(sessionId: string | null) {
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

  async function handleSend(text: string) {
    if (!modelRef) return;
    setPageError(null);

    let targetSessionId = sessionIdParam;
    if (!targetSessionId) {
      const scopeType: TutorScopeType = draftScopeType;
      const scopeId = scopeType === "global" ? null : effectiveTargetId;
      if (scopeType !== "global" && !scopeId) {
        setPageError(t("playground.scopeTargetPlaceholder"));
        return;
      }
      try {
        const created = await api.tutorSessionCreate({
          scopeType,
          scopeId,
          materialId: scopeType === "material" ? scopeId : null,
          providerId: modelRef.providerId,
          modelId: modelRef.model,
        });
        targetSessionId = created.id;
        setSearchParams(
          (prev) => {
            const next = new URLSearchParams(prev);
            next.set("sessionId", created.id);
            return next;
          },
          { replace: true },
        );
        void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      } catch (err) {
        setPageError(errorText(err));
        return;
      }
    }

    await stream.sendMessage({
      sessionId: targetSessionId,
      content: text,
      role,
      providerId: modelRef.providerId,
      modelId: modelRef.model,
      smartSkillMode,
      ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
    });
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
    if (displayedScopeType === "research_project" && activeSession?.scopeId) {
      return `/research/${activeSession.scopeId}`;
    }
    if (displayedScopeType === "paper") {
      const matId = activeSession?.materialId ?? activeSession?.scopeId;
      if (matId) return `/reader/${matId}`;
    }
    return "/courses";
  }, [activeSession?.materialId, activeSession?.scopeId, displayedScopeType, effectiveTargetId]);

  const hasSpecificContext = contextJumpPath !== "/courses";

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col">
      <PageHeader
        title={t("playground.title")}
        description={t("playground.desc")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm text-muted-foreground">{t("playground.scopeLabel")}</span>
            <Select
              aria-label={t("playground.scopeLabel")}
              data-testid="playground-scope-type"
              className="w-36"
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
            </Select>

            {isDraftableScope(displayedScopeType) && displayedScopeType !== "global" && (
              <Select
                aria-label={t("playground.scopeTargetPlaceholder")}
                data-testid="playground-scope-target"
                className="w-48"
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
              </Select>
            )}

            {!isDraftableScope(displayedScopeType) && activeScopeDetailLabel && (
              <Badge
                data-testid="playground-session-scope-detail"
                className="max-w-52 truncate bg-muted text-xs text-foreground"
                title={activeScopeDetailLabel}
              >
                {activeScopeDetailLabel}
              </Badge>
            )}

            <span className="text-sm text-muted-foreground">{t("playground.role")}</span>
            <Select
              aria-label={t("playground.role")}
              className="w-36"
              value={role}
              onChange={(e) => setRole(e.target.value as ModelRole)}
            >
              {ROLES.map((r) => (
                <option key={r} value={r}>
                  {t(`settings.models.role.${r}`)}
                </option>
              ))}
            </Select>
          </div>
        }
      />

      {displayError && (
        <div
          role="alert"
          data-testid="playground-error-banner"
          className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
          {displayError}
        </div>
      )}

      <div
        data-testid="playground-coaches-strip"
        className="ks-glass-chrome mb-3 flex flex-wrap items-center justify-between gap-2 rounded-2xl border px-3.5 py-2"
      >
        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex items-center gap-1.5 pr-1 text-xs font-semibold text-foreground">
            <GraduationCap className="size-4 text-primary" />
            <span>{t("playground.coaches.title")}</span>
            <span className="hidden text-[11px] font-normal text-muted-foreground lg:inline">
              · {t("playground.coaches.subtitle")}
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {COACH_LAUNCHERS.map((coach) => {
              const Icon = coach.icon;
              return (
                <button
                  key={coach.id}
                  type="button"
                  data-testid={`playground-coach-${coach.id}`}
                  title={t(coach.hintKey)}
                  onClick={() => setActiveCoach(coach.id)}
                  className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium text-foreground transition-colors hover:border-primary/45 hover:bg-primary/10"
                >
                  <Icon className={cn("size-3.5 shrink-0", coach.accentClass)} />
                  <span>{t(coach.titleKey)}</span>
                  <span className="hidden text-[10px] font-normal text-muted-foreground xl:inline">
                    {t(coach.hintKey)}
                  </span>
                </button>
              );
            })}
          </div>
        </div>

        <Button
          type="button"
          variant="ghost"
          size="sm"
          data-testid="playground-coaches-context-jump"
          onClick={() => navigate(contextJumpPath)}
          className="h-7 shrink-0 px-2.5 text-xs text-muted-foreground hover:text-foreground"
        >
          <ExternalLink className="size-3.5" />
          <span>
            {hasSpecificContext
              ? t("playground.coaches.openContext")
              : t("playground.coaches.browseCourses")}
          </span>
        </Button>
      </div>

      <div className="flex min-h-0 flex-1 gap-4">
        <Card className="flex w-64 shrink-0 flex-col overflow-hidden">
          <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
            <span className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              {t("playground.sessionsTitle")}
            </span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="playground-new-session-btn"
              onClick={() => selectSession(null)}
            >
              <MessageSquarePlus className="size-3.5" />
              {t("playground.newSession")}
            </Button>
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto p-2">
            {sessions.length === 0 ? (
              <p className="px-2 py-4 text-center text-xs text-muted-foreground">
                {t("playground.noSessions")}
              </p>
            ) : (
              <div className="space-y-1">
                {sessions.map((s) => {
                  const isActive = s.id === sessionIdParam;
                  return (
                    <div
                      key={s.id}
                      data-testid={`playground-session-item-${s.id}`}
                      className={cn(
                        "group flex items-center justify-between gap-1 rounded-md px-2.5 py-2 text-xs transition-colors",
                        isActive
                          ? "bg-primary/10 font-medium text-foreground"
                          : "text-muted-foreground hover:bg-accent hover:text-foreground",
                      )}
                    >
                      <button
                        type="button"
                        className="min-w-0 flex-1 text-left"
                        onClick={() => selectSession(s.id)}
                      >
                        <div className="truncate text-foreground">{s.title}</div>
                        <div className="mt-1 flex items-center gap-1">
                          <Badge className="bg-muted px-1.5 py-0 text-[10px]">
                            {t(`playground.scopes.${s.scopeType}`)}
                          </Badge>
                        </div>
                      </button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("common.delete")}
                        title={t("common.delete")}
                        data-testid={`playground-delete-session-${s.id}`}
                        onClick={() => setConfirmDeleteSession(s)}
                      >
                        <Trash2 className="size-3.5 text-destructive" />
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </Card>

        <Card className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <TutorChatPane
            sessionId={sessionIdParam}
            messages={sessionDetailQuery.data?.messages ?? []}
            pendingTurn={stream.pendingTurn}
            isStreaming={stream.isStreaming}
            lastUsage={stream.lastUsage}
            hasModel={Boolean(modelRef)}
            modelLabel={modelRef?.model ?? null}
            placeholder={t("playground.placeholder")}
            smartSkillMode={smartSkillMode}
            onSmartSkillModeChange={handleSmartSkillModeChange}
            onSend={handleSend}
            onCancel={stream.cancelStream}
            onNavigateCitation={handleNavigateCitation}
            composerExtra={
              <SkillAddonSelector
                stage="tutor"
                scopeKind={
                  activeSession?.scopeType === "paper" ||
                  activeSession?.scopeType === "research_project" ||
                  activeSession?.scopeType === "course" ||
                  activeSession?.scopeType === "plan" ||
                  activeSession?.scopeType === "material"
                    ? activeSession.scopeType
                    : draftScopeType === "global"
                      ? undefined
                      : draftScopeType
                }
                selectedIds={addonSkillIds}
                onChange={setAddonSkillIds}
                compact
              />
            }
          />
        </Card>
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
