import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { MessageSquarePlus, Trash2 } from "lucide-react";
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
import { TutorChatPane } from "@/features/tutor/TutorChatPane";
import { useTutorStream } from "@/features/tutor/useTutorStream";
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

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: draftScopeType === "course",
  });

  const plansQuery = useQuery({
    queryKey: ["plans"],
    queryFn: async () => (await api.planList()) ?? [],
    enabled: draftScopeType === "plan",
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", { scope: "playground" }],
    queryFn: async () => (await api.materialList({})) ?? [],
    enabled: draftScopeType === "material",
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

  const sessions = sessionsQuery.data ?? [];
  const detailError =
    sessionIdParam && sessionDetailQuery.error ? errorText(sessionDetailQuery.error) : null;
  const displayError = pageError ?? detailError;
  const activeSession =
    sessionDetailQuery.data?.session ??
    sessions.find((s) => s.id === sessionIdParam) ??
    null;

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
      setDraftScopeTargetId(activeSession.scopeId ?? "");
    }
  }, [activeSession]);

  const targetOptions = useMemo(() => {
    if (draftScopeType === "course") {
      return (coursesQuery.data ?? []).map((c) => ({ id: c.id, label: c.title }));
    }
    if (draftScopeType === "plan") {
      return (plansQuery.data ?? []).map((p) => ({ id: p.id, label: p.title }));
    }
    if (draftScopeType === "material") {
      return (materialsQuery.data ?? []).map((m) => ({ id: m.id, label: m.title }));
    }
    return [];
  }, [coursesQuery.data, draftScopeType, materialsQuery.data, plansQuery.data]);

  const effectiveTargetId = useMemo(() => {
    if (draftScopeType === "global") return null;
    if (draftScopeTargetId && targetOptions.some((o) => o.id === draftScopeTargetId)) {
      return draftScopeTargetId;
    }
    return targetOptions[0]?.id ?? null;
  }, [draftScopeTargetId, draftScopeType, targetOptions]);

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
    setDraftScopeType(nextScope);
    setDraftScopeTargetId("");
    if (sessionIdParam) {
      selectSession(null);
    }
  }

  function handleScopeTargetChange(nextTargetId: string) {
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
              value={draftScopeType}
              onChange={(e) =>
                handleScopeTypeChange(
                  e.target.value as "global" | "course" | "plan" | "material",
                )
              }
            >
              {PLAYGROUND_SCOPES.map((sc) => (
                <option key={sc} value={sc}>
                  {t(`playground.scopes.${sc}`)}
                </option>
              ))}
            </Select>

            {draftScopeType !== "global" && (
              <Select
                aria-label={t("playground.scopeTargetPlaceholder")}
                data-testid="playground-scope-target"
                className="w-48"
                value={effectiveTargetId ?? ""}
                onChange={(e) => handleScopeTargetChange(e.target.value)}
              >
                {targetOptions.length === 0 ? (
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
