import { useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, BookOpen, ExternalLink, FileCheck2, Play, Sparkles } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { StudyDocument } from "@/components/StudyDocument";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { EmptyState } from "@/components/common";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button, buttonVariants } from "@/components/ui/button";
import { Label, Select } from "@/components/ui/form";
import { PrereqReadinessCard } from "@/features/preview/PrereqReadinessCard";
import { CourseModeControl } from "@/features/plans/CourseModeControl";
import { useErrorText } from "@/lib/errors";
import { api, type Material, type QuestionSource } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export interface PreviewPanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materials: Material[];
  onOpenPractice?: (source?: QuestionSource) => void;
}

export function PreviewPanel({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  materials,
  onOpenPractice,
}: PreviewPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [outLang, setOutLang] = useState("@ui");
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [selectedArtifactId, setSelectedArtifactId] = useState<string>("");
  const [startingSkill, setStartingSkill] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );
  const hasReadyMaterials = readyMaterials.length > 0;

  const effectiveCourseId = planId ? null : (courseId ?? null);

  const previewArtifactsQuery = useQuery({
    queryKey: [
      "artifacts",
      {
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        stage: "preview",
      },
    ],
    queryFn: () =>
      api.artifactsList({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        stage: "preview",
      }),
    enabled: Boolean(effectiveCourseId || materialId || planId),
  });

  const diagnosticQuestionsQuery = useQuery({
    queryKey: [
      "questions",
      {
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        source: "diagnostic",
      },
    ],
    queryFn: () =>
      api.questionsList({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        source: "diagnostic",
      }),
    enabled: Boolean(effectiveCourseId || materialId || planId),
  });

  const artifacts = useMemo(
    () => previewArtifactsQuery.data ?? [],
    [previewArtifactsQuery.data],
  );

  useEffect(() => {
    if (artifacts.length === 0) {
      setSelectedArtifactId("");
      return;
    }
    if (!artifacts.some((a) => a.id === selectedArtifactId)) {
      setSelectedArtifactId(artifacts[0].id);
    }
  }, [artifacts, selectedArtifactId]);

  const activeArtifactId = selectedArtifactId || artifacts[0]?.id || "";
  const artifactDetailQuery = useQuery({
    queryKey: ["artifact", activeArtifactId],
    queryFn: () => api.artifactGet(activeArtifactId),
    enabled: Boolean(activeArtifactId),
  });

  const startPreviewSkill = async (skillId: string) => {
    setActionError(null);
    setStartingSkill(skillId);
    try {
      const task = await api.taskStartSkill(
        {
          skillId,
          scopeKind,
          scopeId,
          outLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
      await qc.invalidateQueries({ queryKey: ["tasks"] });
      openDrawer(task.id);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setStartingSkill(null);
    }
  };

  const diagnosticCount = diagnosticQuestionsQuery.data?.length ?? 0;

  return (
    <div className="space-y-6" data-testid="preview-panel">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">{t("preview.title")}</h2>
          <p className="text-sm text-muted-foreground">{t("preview.desc")}</p>
        </div>
        <div className="flex items-center gap-2">
          <Label htmlFor="preview-out-lang" className="text-xs text-muted-foreground">
            {t("generate.outLangLabel")}
          </Label>
          <Select
            id="preview-out-lang"
            value={outLang}
            onChange={(e) => setOutLang(e.target.value)}
            className="h-8 w-40 text-xs"
          >
            <option value="@ui">{t("generate.outLangFollowUi")}</option>
            <option value="zh-CN">中文 (zh-CN)</option>
            <option value="en-US">English (en-US)</option>
          </Select>
        </div>
      </div>

      <CourseModeControl
        planId={planId}
        courseId={courseId ?? (scopeKind === "course" ? scopeId : null)}
        materials={materials}
      />

      {!hasReadyMaterials && (
        <div className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-800 dark:text-amber-300">
          <AlertTriangle className="size-4 shrink-0" />
          <span>{t("preview.noReadyMaterials")}</span>
        </div>
      )}

      {actionError && (
        <div
          role="alert"
          data-testid="preview-action-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      <SkillAddonSelector
        stage="preview"
        scopeKind={scopeKind}
        selectedIds={addonSkillIds}
        onChange={setAddonSkillIds}
        compact
      />

      <div className="grid gap-4 @min-[680px]/workspace:grid-cols-2">
        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <BookOpen className="size-4 text-primary" />
              {t("preview.guide.title")}
            </CardTitle>
            <CardDescription>{t("preview.guide.desc")}</CardDescription>
          </CardHeader>
          <CardContent>
            <Button
              type="button"
              data-testid="preview-generate-guide-btn"
              disabled={!hasReadyMaterials || startingSkill !== null}
              onClick={() => void startPreviewSkill("ks.preview.guide")}
            >
              <Sparkles className="size-4" />
              {startingSkill === "ks.preview.guide"
                ? t("preview.guide.generating")
                : t("preview.guide.generate")}
            </Button>
          </CardContent>
        </Card>

        <Card>
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <FileCheck2 className="size-4 text-primary" />
              {t("preview.diagnostic.title")}
            </CardTitle>
            <CardDescription>{t("preview.diagnostic.desc")}</CardDescription>
          </CardHeader>
          <CardContent className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              data-testid="preview-generate-diagnostic-btn"
              disabled={!hasReadyMaterials || startingSkill !== null}
              onClick={() => void startPreviewSkill("ks.preview.diagnostic-quiz")}
            >
              <Sparkles className="size-4" />
              {startingSkill === "ks.preview.diagnostic-quiz"
                ? t("preview.diagnostic.generating")
                : t("preview.diagnostic.generate")}
            </Button>
            {diagnosticCount > 0 && (
              <Button
                type="button"
                variant="secondary"
                data-testid="preview-start-diagnostic-btn"
                onClick={() => onOpenPractice?.("diagnostic")}
              >
                <Play className="size-4" />
                {t("preview.diagnostic.startQuiz", { count: diagnosticCount })}
              </Button>
            )}
          </CardContent>
        </Card>
      </div>

      <PrereqReadinessCard
        scopeKind={scopeKind}
        scopeId={scopeId}
        courseId={courseId}
        materialId={materialId}
        planId={planId}
        hasReadyMaterials={hasReadyMaterials}
        outLang={outLang}
        addonSkillIds={addonSkillIds}
      />

      {previewArtifactsQuery.isLoading ? (
        <div className="py-8 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : artifacts.length === 0 ? (
        <EmptyState
          icon={BookOpen}
          title={t("preview.guide.empty")}
          description={t("preview.guide.desc")}
        />
      ) : (
        <Card data-testid="preview-guide-viewer">
          <CardHeader className="pb-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <CardTitle className="text-base">
                  {artifactDetailQuery.data?.summary.title ?? artifacts[0].title}
                </CardTitle>
                <Badge className="bg-muted">{t("workspace.tabs.preview")}</Badge>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                {artifacts.length > 1 && (
                  <Select
                    aria-label={t("preview.guide.selectArtifact")}
                    value={activeArtifactId}
                    onChange={(e) => setSelectedArtifactId(e.target.value)}
                    className="h-8 max-w-xs text-xs"
                  >
                    {artifacts.map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.title}
                      </option>
                    ))}
                  </Select>
                )}
                {activeArtifactId && (
                  <Link
                    to={`/artifacts/${activeArtifactId}`}
                    className={buttonVariants({ variant: "outline", size: "sm" })}
                  >
                    <ExternalLink className="size-3.5" />
                    {t("preview.guide.openFull")}
                  </Link>
                )}
              </div>
            </div>
          </CardHeader>
          <CardContent>
            {artifactDetailQuery.isLoading ? (
              <div className="py-6 text-sm text-muted-foreground">{t("common.loading")}</div>
            ) : artifactDetailQuery.data ? (
              <StudyDocument
                summary={artifactDetailQuery.data.summary}
                content={artifactDetailQuery.data.contentMd}
                citations={artifactDetailQuery.data.citations}
                autoResolveCitations={false}
              />
            ) : null}
          </CardContent>
        </Card>
      )}
    </div>
  );
}
