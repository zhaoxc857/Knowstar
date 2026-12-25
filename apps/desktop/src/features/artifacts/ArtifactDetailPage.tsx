import { useCallback, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowLeft, BookmarkPlus, CheckCircle2, Download, GraduationCap, Sparkles, Trash2, Wrench, X } from "lucide-react";
import { useLocation, useNavigate, useParams } from "react-router";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { SandboxFrame } from "@/components/SandboxFrame";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent } from "@/components/ui/card";
import { Input, Label } from "@/components/ui/form";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { useErrorText } from "@/lib/errors";
import { api, type SandboxRuntimeError } from "@/lib/ipc";
import { invalidateAfterArtifactMutation } from "@/lib/learningCacheSync";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

const MAX_REPAIR_ROUNDS = 2;
const RESEARCH_LIBRARY_COURSE_ID = "__research_library__";

function parseArtifactMetadata(metadataJson: string): {
  repairRounds: number;
  templateSlug: string | null;
  researchProjectId: string | null;
  paperId: string | null;
} {
  try {
    const parsed = JSON.parse(metadataJson) as Record<string, unknown>;
    const rounds =
      typeof parsed.repairRounds === "number" && Number.isFinite(parsed.repairRounds)
        ? Math.max(0, Math.floor(parsed.repairRounds))
        : 0;
    const templateSlug =
      typeof parsed.templateSlug === "string" && parsed.templateSlug.trim()
        ? parsed.templateSlug.trim()
        : null;
    const researchProjectId =
      typeof parsed.researchProjectId === "string" && parsed.researchProjectId.trim()
        ? parsed.researchProjectId.trim()
        : null;
    const paperId =
      typeof parsed.paperId === "string" && parsed.paperId.trim()
        ? parsed.paperId.trim()
        : null;
    return { repairRounds: rounds, templateSlug, researchProjectId, paperId };
  } catch {
    return { repairRounds: 0, templateSlug: null, researchProjectId: null, paperId: null };
  }
}

function resolveArtifactFallbackRoute(
  summary: { planId: string | null; courseId: string | null } | undefined,
  meta: { researchProjectId: string | null; paperId: string | null },
): string {
  if (meta.researchProjectId) {
    return `/research/${meta.researchProjectId}`;
  }
  if (meta.paperId || summary?.courseId === RESEARCH_LIBRARY_COURSE_ID) {
    return "/research";
  }
  if (summary?.planId) {
    return `/plans/${summary.planId}?tab=artifacts`;
  }
  if (summary?.courseId) {
    return `/courses/${summary.courseId}?tab=artifacts`;
  }
  return "/";
}

export function ArtifactDetailPage() {
  const { artifactId } = useParams<{ artifactId: string }>();
  return <ArtifactDetailBody key={artifactId ?? ""} artifactId={artifactId} />;
}

function ArtifactDetailBody({ artifactId }: { artifactId: string | undefined }) {
  const location = useLocation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const openTutor = useTutorDrawerStore((s) => s.openTutor);
  const [actionError, setActionError] = useState<string | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);
  const [runtimeError, setRuntimeError] = useState<SandboxRuntimeError | null>(null);
  const [repairRoundOverride, setRepairRoundOverride] = useState<number | null>(null);
  const [repairSummary, setRepairSummary] = useState<string | null>(null);
  const [sandboxReloadNonce, setSandboxReloadNonce] = useState(0);
  const [saveTemplateOpen, setSaveTemplateOpen] = useState(false);
  const [tplNameZh, setTplNameZh] = useState("");
  const [tplNameEn, setTplNameEn] = useState("");
  const [tplCategory, setTplCategory] = useState("custom");
  const [tplSavedMsg, setTplSavedMsg] = useState<string | null>(null);
  const [defenseOpen, setDefenseOpen] = useState(false);

  const canGoBack =
    location.key !== "default" ||
    (typeof window !== "undefined" &&
      typeof window.history.state?.idx === "number" &&
      window.history.state.idx > 0);

  const handleBack = (fallback = "/") => {
    if (canGoBack) {
      navigate(-1);
    } else {
      navigate(fallback, { replace: true });
    }
  };

  const artifactQuery = useQuery({
    queryKey: ["artifact", artifactId],
    queryFn: () => api.artifactGet(artifactId!),
    enabled: Boolean(artifactId),
  });

  const deleteMutation = useMutation({
    mutationFn: () => api.artifactDelete(artifactId!),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await invalidateAfterArtifactMutation(qc, { includeResearch: true });
      const data = artifactQuery.data;
      const meta = parseArtifactMetadata(data?.metadataJson ?? "{}");
      handleBack(resolveArtifactFallbackRoute(data?.summary, meta));
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const repairMutation = useMutation({
    mutationFn: (errReport: SandboxRuntimeError) =>
      api.interactiveArtifactRepair(artifactId!, errReport),
    onMutate: () => {
      setActionError(null);
      setRepairSummary(null);
    },
    onSuccess: async (res) => {
      qc.setQueryData(["artifact", artifactId], res.artifact);
      await qc.invalidateQueries({ queryKey: ["artifact", artifactId] });
      setRepairRoundOverride(res.repairRound);
      setRepairSummary(res.repairedSummary);
      setRuntimeError(null);
      setSandboxReloadNonce((n) => n + 1);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const saveTemplateMutation = useMutation({
    mutationFn: async () => {
      const content = artifactQuery.data?.contentMd ?? "";
      const fallbackTitle = artifactQuery.data?.summary.title ?? "Custom Template";
      const zh = tplNameZh.trim() || fallbackTitle;
      const en = tplNameEn.trim() || zh;
      return api.interactiveTemplateSave({
        name: { "zh-CN": zh, "en-US": en },
        category: tplCategory.trim() || "custom",
        htmlTemplate: content,
      });
    },
    onMutate: () => {
      setActionError(null);
      setTplSavedMsg(null);
    },
    onSuccess: async () => {
      setTplSavedMsg(t("interactive.templateSaved"));
      setSaveTemplateOpen(false);
      await qc.invalidateQueries({ queryKey: ["interactiveTemplates"] });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const handleRuntimeError = useCallback((errReport: SandboxRuntimeError) => {
    setRuntimeError(errReport);
  }, []);

  const parsedMeta = useMemo(
    () => parseArtifactMetadata(artifactQuery.data?.metadataJson ?? "{}"),
    [artifactQuery.data?.metadataJson],
  );

  if (artifactQuery.isLoading) {
    return (
      <div className="py-12 text-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (artifactQuery.error || !artifactQuery.data) {
    return (
      <div className="space-y-4">
        <Button type="button" variant="ghost" size="sm" onClick={() => handleBack("/")}>
          <ArrowLeft className="size-4" />
          {t("common.back")}
        </Button>
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {artifactQuery.error ? errorText(artifactQuery.error) : t("artifacts.notFound")}
        </div>
      </div>
    );
  }

  const { summary, contentMd, citations } = artifactQuery.data;
  const isInteractive = summary.outputType === "interactive_html";
  const isTransferChallenge = summary.skillId === "ks.practice.transfer-challenge";
  const defenseScopeKind = summary.planId
    ? "plan"
    : summary.courseId && summary.courseId !== RESEARCH_LIBRARY_COURSE_ID
      ? "course"
      : summary.materialId
        ? "material"
        : "global";
  const defenseScopeId = summary.planId
    ? summary.planId
    : summary.courseId && summary.courseId !== RESEARCH_LIBRARY_COURSE_ID
      ? summary.courseId
      : (summary.materialId ?? null);
  const repairRound = repairRoundOverride ?? parsedMeta.repairRounds;
  const repairExhausted = repairRound >= MAX_REPAIR_ROUNDS;
  const fallbackRoute = resolveArtifactFallbackRoute(summary, parsedMeta);
  const citationCount = Object.keys(citations ?? {}).length;
  const dateFmt = new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "medium",
    timeStyle: "short",
  });

  const openSaveTemplateModal = () => {
    setTplNameZh(summary.title);
    setTplNameEn(summary.title);
    setTplCategory(parsedMeta.templateSlug ?? "custom");
    setTplSavedMsg(null);
    setSaveTemplateOpen(true);
  };

  return (
    <div className="min-w-0 space-y-5" data-testid="artifact-detail-page">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <Button type="button" variant="ghost" size="sm" onClick={() => handleBack(fallbackRoute)}>
          <ArrowLeft className="size-4" />
          {t("common.back")}
        </Button>
        <div className="flex flex-wrap items-center gap-2">
          {isTransferChallenge && (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              data-testid="artifact-transfer-defense-btn"
              onClick={() => setDefenseOpen(true)}
            >
              <GraduationCap className="size-3.5 text-primary" />
              {t("practice.transferChallenge.defendArtifactAction")}
            </Button>
          )}
          {isInteractive && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="artifact-save-template-btn"
              onClick={openSaveTemplateModal}
            >
              <BookmarkPlus className="size-3.5 text-primary" />
              {t("interactive.saveAsTemplate")}
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="artifact-ask-tutor-btn"
            onClick={() => {
              const scopeType = parsedMeta.paperId
                ? "paper"
                : parsedMeta.researchProjectId
                  ? "research_project"
                  : summary.planId
                    ? "plan"
                    : summary.courseId && summary.courseId !== RESEARCH_LIBRARY_COURSE_ID
                      ? "course"
                      : summary.materialId
                        ? "material"
                        : "global";
              const scopeId = parsedMeta.paperId
                ? parsedMeta.paperId
                : parsedMeta.researchProjectId
                  ? parsedMeta.researchProjectId
                  : summary.planId
                    ? summary.planId
                    : summary.courseId && summary.courseId !== RESEARCH_LIBRARY_COURSE_ID
                      ? summary.courseId
                      : (summary.materialId ?? null);
              openTutor({
                scopeType,
                scopeId,
                paperProjectId: parsedMeta.paperId ? parsedMeta.researchProjectId : null,
                materialId: summary.materialId,
                artifactId: summary.id,
                label: summary.title,
              });
            }}
          >
            <Sparkles className="size-3.5 text-primary" />
            {t("tutor.askAction")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="artifact-export-btn"
            onClick={() => setExportOpen(true)}
          >
            <Download className="size-3.5" />
            {t("export.action")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={deleteMutation.isPending}
            onClick={() => setConfirmDeleteOpen(true)}
          >
            <Trash2 className="size-3.5 text-destructive" />
            {t("common.delete")}
          </Button>
        </div>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError}
        </div>
      )}

      {tplSavedMsg && (
        <div
          role="status"
          data-testid="artifact-template-saved-banner"
          className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <CheckCircle2 className="size-4 shrink-0" />
          <span>{tplSavedMsg}</span>
        </div>
      )}

      {isInteractive && runtimeError && (
        <div
          role="alert"
          data-testid="interactive-repair-banner"
          className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-xs"
        >
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200">
              <AlertTriangle className="size-4 shrink-0" />
              <span>{t("interactive.repairBanner")}</span>
              <Badge className="ks-glass-surface text-[11px]">
                {t("interactive.repairRounds", {
                  round: repairRound,
                  max: MAX_REPAIR_ROUNDS,
                })}
              </Badge>
            </div>
            <p className="text-muted-foreground">
              {t("interactive.runtimeError", { message: runtimeError.message })}
            </p>
            {repairExhausted && (
              <p className="font-medium text-destructive">
                {t("interactive.repairExhausted", { max: MAX_REPAIR_ROUNDS })}
              </p>
            )}
          </div>
          <Button
            type="button"
            size="sm"
            data-testid="interactive-repair-btn"
            disabled={repairExhausted || repairMutation.isPending}
            onClick={() => repairMutation.mutate(runtimeError)}
          >
            <Wrench className="size-3.5" />
            {repairMutation.isPending
              ? t("interactive.repairing")
              : t("interactive.repairAction")}
          </Button>
        </div>
      )}

      {isInteractive && !runtimeError && repairSummary && (
        <div
          role="status"
          data-testid="interactive-repair-summary"
          className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-4 py-2.5 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <span>
            {t("interactive.repairRounds", {
              round: repairRound,
              max: MAX_REPAIR_ROUNDS,
            })}{" "}
            · {repairSummary}
          </span>
          <button
            type="button"
            aria-label={t("common.close")}
            onClick={() => setRepairSummary(null)}
            className="rounded p-0.5 hover:bg-emerald-500/20"
          >
            <X className="size-3.5" />
          </button>
        </div>
      )}

      <div className="ks-glass-header-plinth ks-glass-chrome min-w-0 space-y-2 rounded-2xl border px-5 py-4">
        <h1 className="text-2xl font-semibold tracking-tight break-words text-foreground">{summary.title}</h1>
        <div className="flex flex-wrap items-center gap-2">
          <Badge className="bg-muted">{summary.skillId}</Badge>
          {isInteractive && (
            <Badge
              data-testid="artifact-interactive-badge"
              className="border-primary/40 bg-primary/10 text-primary"
            >
              {t("interactive.badge")}
            </Badge>
          )}
          {summary.detailTier && (
            <Badge className="border-primary/40 bg-primary/10 text-primary">
              {t(`generate.detailTiers.${summary.detailTier}`, {
                defaultValue: summary.detailTier,
              })}
            </Badge>
          )}
          <Badge className="bg-muted">{summary.outLang}</Badge>
          <Badge className="bg-muted">
            {t("artifacts.citationCount", { count: citationCount })}
          </Badge>
          <span className="text-xs text-foreground/75">
            {dateFmt.format(new Date(summary.createdAt))}
          </span>
        </div>
      </div>

      <Card className="min-w-0 overflow-hidden">
        {isInteractive ? (
          <CardContent className="h-[72vh] min-h-[480px] min-w-0 p-3">
            <SandboxFrame
              key={`${summary.id}-${sandboxReloadNonce}`}
              artifactId={summary.id}
              title={summary.title}
              onRuntimeError={handleRuntimeError}
            />
          </CardContent>
        ) : (
          <CardContent className="min-w-0 p-6">
            <DocRenderer
              content={contentMd}
              citations={citations}
              enableSelectionMenu
              selectionContext={{
                courseId: summary.courseId,
                materialId: summary.materialId,
                planId: summary.planId,
                artifactId: summary.id,
                paperId: parsedMeta.paperId,
                researchProjectId: parsedMeta.researchProjectId,
                label: summary.title,
              }}
            />
          </CardContent>
        )}
      </Card>

      <ExportModal
        isOpen={exportOpen}
        onClose={() => setExportOpen(false)}
        artifacts={[summary]}
        availableFormats={
          isInteractive
            ? ["html"]
            : ["markdown", "markdown_zip", "docx", "pdf", "html"]
        }
      />

      {saveTemplateOpen && (
        <div
          data-testid="save-template-modal-backdrop"
          className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget && !saveTemplateMutation.isPending) {
              setSaveTemplateOpen(false);
            }
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            data-testid="save-template-modal"
            className="ks-glass-dense w-full max-w-md rounded-2xl border p-5"
          >
            <div className="mb-4 flex items-center justify-between">
              <h2 className="text-base font-semibold">{t("interactive.saveTemplateTitle")}</h2>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("common.close")}
                disabled={saveTemplateMutation.isPending}
                onClick={() => setSaveTemplateOpen(false)}
              >
                <X className="size-4" />
              </Button>
            </div>
            <div className="space-y-3">
              <div className="space-y-1">
                <Label htmlFor="save-tpl-zh">{t("interactive.templateNameZh")}</Label>
                <Input
                  id="save-tpl-zh"
                  data-testid="save-template-name-zh"
                  value={tplNameZh}
                  disabled={saveTemplateMutation.isPending}
                  onChange={(e) => setTplNameZh(e.target.value)}
                />
              </div>
              <div className="space-y-1">
                <Label htmlFor="save-tpl-en">{t("interactive.templateNameEn")}</Label>
                <Input
                  id="save-tpl-en"
                  data-testid="save-template-name-en"
                  value={tplNameEn}
                  disabled={saveTemplateMutation.isPending}
                  onChange={(e) => setTplNameEn(e.target.value)}
                />
              </div>
              <div className="space-y-1">
                <Label htmlFor="save-tpl-cat">{t("interactive.templateCategory")}</Label>
                <Input
                  id="save-tpl-cat"
                  data-testid="save-template-category"
                  value={tplCategory}
                  disabled={saveTemplateMutation.isPending}
                  onChange={(e) => setTplCategory(e.target.value)}
                />
              </div>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                disabled={saveTemplateMutation.isPending}
                onClick={() => setSaveTemplateOpen(false)}
              >
                {t("common.cancel")}
              </Button>
              <Button
                type="button"
                data-testid="save-template-submit"
                disabled={saveTemplateMutation.isPending || (!tplNameZh.trim() && !tplNameEn.trim())}
                onClick={() => saveTemplateMutation.mutate()}
              >
                {saveTemplateMutation.isPending ? t("interactive.saving") : t("common.save")}
              </Button>
            </div>
          </div>
        </div>
      )}

      <ConfirmModal
        isOpen={confirmDeleteOpen}
        title={t("common.delete")}
        description={t("artifacts.deleteConfirm", { title: summary.title })}
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeleteOpen(false)}
        onConfirm={() =>
          deleteMutation.mutate(undefined, {
            onSettled: () => setConfirmDeleteOpen(false),
          })
        }
      />

      {isTransferChallenge && defenseOpen && (
        <SpecializedAgentModal
          isOpen
          onClose={() => setDefenseOpen(false)}
          agentId="feynman-examiner"
          title={summary.title}
          scopeKind={defenseScopeKind}
          scopeId={defenseScopeId}
          defenseMode
          transferContext={contentMd.slice(0, 2400)}
        />
      )}
    </div>
  );
}
