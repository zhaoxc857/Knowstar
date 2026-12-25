import { useCallback, useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpen,
  BookOpenCheck,
  ChevronDown,
  ChevronUp,
  Download,
  ExternalLink,
  FileText,
  FolderPlus,
  Loader2,
  Puzzle,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Link, useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/app/useSettings";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorForm } from "@/components/ReviewDocGeneratorForm";
import { Button, buttonVariants } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import { api, type Material, type ResolvedChunk } from "@/lib/ipc";
import { invalidateAfterMaterialOrCourseMutation } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";

function deriveWorkspaceTitle(
  typedName: string,
  paths: string[],
  sourceDir: string | null | undefined,
  fallbackLabel: string,
): string {
  if (typedName.trim()) return typedName.trim();
  if (sourceDir && sourceDir.trim()) {
    const dirParts = sourceDir.split(/[/\\]/).filter(Boolean);
    const folderName = dirParts[dirParts.length - 1];
    if (folderName) return folderName;
  }
  const firstPath = paths[0];
  if (firstPath) {
    const fileParts = firstPath.split(/[/\\]/).filter(Boolean);
    const fileName = fileParts[fileParts.length - 1];
    if (fileName) {
      const stripped = fileName.replace(/\.[^.]+$/, "").trim();
      if (stripped) return stripped;
    }
  }
  return fallbackLabel;
}

export function ReviewStudioPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { resolvedTheme } = useSettings();

  const [mode, setMode] = useState<"new" | "existing">("new");
  const [modeExplicit, setModeExplicit] = useState(false);
  const [newTopicName, setNewTopicName] = useState("");
  const [selectedCourseId, setSelectedCourseId] = useState<string>("");
  const [selectedArtifactId, setSelectedArtifactId] = useState<string | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const [hasImportedInSession, setHasImportedInSession] = useState(false);
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);

  const coursesQuery = useQuery({
    queryKey: ["courses"],
    queryFn: async () => (await api.courseList()) ?? [],
  });

  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);

  // Auto-select existing course if courses exist and the user hasn't explicitly toggled mode yet.
  useEffect(() => {
    if (modeExplicit) return;
    if (courses.length > 0) {
      setMode("existing");
      setSelectedCourseId((prev) =>
        prev && courses.some((c) => c.id === prev) ? prev : courses[0].id,
      );
    }
  }, [courses, modeExplicit]);

  const effectiveCourseId =
    mode === "existing"
      ? selectedCourseId || courses[0]?.id || null
      : null;

  const activeCourse = useMemo(
    () => courses.find((c) => c.id === effectiveCourseId) ?? null,
    [courses, effectiveCourseId],
  );

  const materialsQuery = useQuery({
    queryKey: ["materials", "course", effectiveCourseId],
    queryFn: async () =>
      effectiveCourseId ? ((await api.materialList({ courseId: effectiveCourseId })) ?? []) : [],
    enabled: Boolean(effectiveCourseId),
  });

  const materials = useMemo(() => materialsQuery.data ?? [], [materialsQuery.data]);
  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );
  const totalPages = useMemo(
    () => materials.reduce((sum, m) => sum + (m.pageCount || 0), 0),
    [materials],
  );
  const isCollapsed =
    userExpanded === false
      ? materials.length > 0
      : readyMaterials.length > 0 && !hasImportedInSession && userExpanded !== true;

  const artifactsQuery = useQuery({
    queryKey: ["artifacts", "review-studio", effectiveCourseId],
    queryFn: async () =>
      effectiveCourseId
        ? ((await api.artifactsList({ courseId: effectiveCourseId, stage: "review" })) ?? [])
        : [],
    enabled: Boolean(effectiveCourseId),
  });

  const reviewArtifacts = useMemo(() => artifactsQuery.data ?? [], [artifactsQuery.data]);

  const activeArtifactId = useMemo(() => {
    if (selectedArtifactId && reviewArtifacts.some((a) => a.id === selectedArtifactId)) {
      return selectedArtifactId;
    }
    return reviewArtifacts[0]?.id ?? null;
  }, [reviewArtifacts, selectedArtifactId]);

  const artifactDetailQuery = useQuery({
    queryKey: ["artifact", activeArtifactId],
    queryFn: () => api.artifactGet(activeArtifactId!),
    enabled: Boolean(activeArtifactId),
    placeholderData: (prev) => (activeArtifactId ? prev : undefined),
  });

  const handleNavigateCitation = useCallback(
    (chunk: ResolvedChunk) => {
      void navigate(`/reader/${chunk.materialId}?page=${chunk.pageStart}`);
    },
    [navigate],
  );

  const deleteMaterialMut = useMutation({
    mutationFn: (materialId: string) => api.materialDelete(materialId),
    onSuccess: async () => {
      await invalidateAfterMaterialOrCourseMutation(qc);
    },
  });

  const handleBeforeBatchImport = async (
    paths: string[],
    sourceDir?: string | null,
  ): Promise<string | null> => {
    setHasImportedInSession(true);
    setUserExpanded((prev) => (prev === false ? true : prev));
    if (effectiveCourseId) {
      return effectiveCourseId;
    }
    const title = deriveWorkspaceTitle(
      newTopicName,
      paths,
      sourceDir,
      t("reviewStudio.defaultTopicName"),
    );
    const created = await api.courseCreate(title, null);
    await invalidateAfterMaterialOrCourseMutation(qc);
    setModeExplicit(true);
    setMode("existing");
    setSelectedCourseId(created.id);
    setNewTopicName("");
    return created.id;
  };

  const handleBatchComplete = (_imported: Material[]) => {
    setHasImportedInSession(true);
    setUserExpanded((prev) => (prev === false ? true : prev));
    void invalidateAfterMaterialOrCourseMutation(qc);
  };

  const activeArtifactSummary = reviewArtifacts.find((a) => a.id === activeArtifactId) ?? null;

  return (
    <div data-testid="review-studio-page" className="@container/studio min-w-0 space-y-4">
      <LearningSpaceTabs activeTab="reviewStudio" />
      {/* Header */}
      <div className="ks-glass-header-plinth ks-glass-chrome flex flex-wrap items-center justify-between gap-3 rounded-2xl border px-4 py-3">
        <div className="min-w-0 flex-[1_1_23rem] space-y-1">
          <div className="flex items-center gap-2">
            <BookOpenCheck className="size-6 shrink-0 text-primary" />
            <h1 className="text-2xl font-semibold tracking-tight text-foreground">
              {t("reviewStudio.title")}
            </h1>
          </div>
          <p className="ks-hint hidden max-w-prose @min-[850px]/studio:block">
            {t("reviewStudio.subtitle")}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Link
            to="/courses"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <BookOpen className="size-3.5" />
            {t("reviewStudio.manageCourses")}
          </Link>
          <Link
            to="/skills"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <Puzzle className="size-3.5" />
            {t("skills.manageLink")}
          </Link>
        </div>
      </div>

      {/* Step 1: One-click multi-file / folder import & workspace selector */}
      <Card data-testid="review-studio-import-card" className="min-w-0">
        <CardHeader className="space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2">
              <Badge className="border-primary/40 bg-primary/10 text-primary">
                {t("reviewStudio.step1Badge")}
              </Badge>
              <CardTitle className="text-base">{t("reviewStudio.step1Title")}</CardTitle>
            </div>
            <div className="inline-flex max-w-full flex-wrap rounded-lg border border-border bg-muted/40 p-1">
              <button
                type="button"
                data-testid="review-studio-mode-new"
                aria-pressed={mode === "new"}
                onClick={() => {
                  setModeExplicit(true);
                  setMode("new");
                  setUserExpanded(true);
                }}
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium transition-colors",
                  mode === "new"
                    ? "ks-glass-pill border text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <FolderPlus className="size-3.5" />
                {t("reviewStudio.modeNew")}
              </button>
              <button
                type="button"
                data-testid="review-studio-mode-existing"
                aria-pressed={mode === "existing"}
                disabled={courses.length === 0}
                onClick={() => {
                  setModeExplicit(true);
                  setMode("existing");
                  if (!selectedCourseId && courses[0]) {
                    setSelectedCourseId(courses[0].id);
                  }
                }}
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-45",
                  mode === "existing"
                    ? "ks-glass-pill border text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <BookOpen className="size-3.5" />
                {t("reviewStudio.modeExisting")}
              </button>
            </div>
          </div>
          {!isCollapsed && <CardDescription>{t("reviewStudio.step1Desc")}</CardDescription>}
        </CardHeader>

        <CardContent className="space-y-4">
          {mode === "new" ? (
            <div className="space-y-1.5">
              <Label htmlFor="review-studio-new-topic">
                {t("reviewStudio.newTopicLabel")}
              </Label>
              <Input
                id="review-studio-new-topic"
                data-testid="review-studio-new-name-input"
                value={newTopicName}
                onChange={(e) => setNewTopicName(e.target.value)}
                placeholder={t("reviewStudio.newTopicPlaceholder")}
              />
              {courses.length === 0 && (
                <p className="text-xs text-muted-foreground">
                  {t("reviewStudio.noCoursesYet")}
                </p>
              )}
            </div>
          ) : (
            <div className="flex flex-col gap-2 @min-[640px]/studio:flex-row @min-[640px]/studio:items-end">
              <div className="min-w-0 flex-1 space-y-1.5">
                <Label htmlFor="review-studio-course-select">
                  {t("reviewStudio.selectCourseLabel")}
                </Label>
                <Select
                  id="review-studio-course-select"
                  data-testid="review-studio-course-select"
                  value={effectiveCourseId ?? ""}
                  onChange={(e) => {
                    setSelectedCourseId(e.target.value);
                    setSelectedArtifactId(null);
                    setHasImportedInSession(false);
                    setUserExpanded(null);
                  }}
                >
                  {courses.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.title}
                    </option>
                  ))}
                </Select>
              </div>
              {activeCourse && (
                <Link
                  to={`/courses/${activeCourse.id}`}
                  className={buttonVariants({ variant: "outline", size: "sm" })}
                >
                  <ExternalLink className="size-3.5" />
                  {t("reviewStudio.openCourse")}
                </Link>
              )}
            </div>
          )}

          <div
            data-testid="review-studio-import-capsule"
            data-collapsed={isCollapsed ? "true" : "false"}
            onDragEnter={() => setUserExpanded(true)}
            onDragOver={() => setUserExpanded(true)}
            className={cn(
              "rounded-2xl transition-colors",
              materials.length > 0 && "ks-glass-surface border px-4 py-3",
            )}
          >
            {materials.length > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex min-w-0 items-center gap-2.5">
                  <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary/14 text-primary">
                    <FileText className="size-4" />
                  </div>
                  <span className="truncate text-sm font-medium text-foreground tabular-nums">
                    {t("reviewStudio.capsule.readySummary", {
                      ready: readyMaterials.length,
                      total: materials.length,
                      pages: totalPages,
                      defaultValue:
                        "已就绪 {{ready}} / {{total}} 份复习资料 · 共 {{pages}} 页",
                    })}
                  </span>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="review-studio-import-toggle"
                  aria-expanded={!isCollapsed}
                  onClick={() => setUserExpanded(isCollapsed)}
                  className="shrink-0"
                >
                  {isCollapsed ? (
                    <>
                      <ChevronDown className="size-3.5" />
                      {t("reviewStudio.capsule.expandImport", {
                        defaultValue: "展开导入与资料管理",
                      })}
                    </>
                  ) : (
                    <>
                      <ChevronUp className="size-3.5" />
                      {t("reviewStudio.capsule.collapseImport", {
                        defaultValue: "收起导入面板",
                      })}
                    </>
                  )}
                </Button>
              </div>
            )}

            <div
              onDragEnter={() => setUserExpanded(true)}
              onDragOver={() => setUserExpanded(true)}
              inert={isCollapsed}
              onFocusCapture={() => setUserExpanded(true)}
              onChangeCapture={() => setUserExpanded(true)}
              className={cn(
                "grid transition-[grid-template-rows,opacity] duration-200",
                isCollapsed
                  ? "grid-rows-[0fr] opacity-0 pointer-events-none"
                  : cn("grid-rows-[1fr] opacity-100", materials.length > 0 && "mt-3"),
              )}
            >
              <div className="min-h-0 overflow-hidden space-y-4">
                <MaterialImportPanel
                  courseId={effectiveCourseId}
                  prominentActions
                  onBeforeBatchImport={handleBeforeBatchImport}
                  onImported={() => {
                    setHasImportedInSession(true);
                    setUserExpanded((prev) => (prev === false ? true : prev));
                  }}
                  onBatchComplete={handleBatchComplete}
                />

                {effectiveCourseId && materials.length > 0 && (
                  <div
                    data-testid="review-studio-materials-list"
                    className="space-y-2 rounded-xl border border-border/80 bg-muted/20 p-3"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                      <span className="font-medium text-foreground">
                        {t("reviewStudio.materialsTitle")}
                      </span>
                      <span className="text-muted-foreground">
                        {t("reviewStudio.materialsCount", {
                          total: materials.length,
                          ready: readyMaterials.length,
                        })}
                      </span>
                    </div>
                    <div className="grid gap-2 @min-[780px]/studio:grid-cols-2">
                      {materials.map((m) => (
                        <div
                          key={m.id}
                          data-testid={`review-studio-material-${m.id}`}
                          className="ks-glass-surface flex min-w-0 items-center justify-between gap-2 rounded-lg border px-2.5 py-2 text-xs"
                        >
                          <div className="flex min-w-0 items-center gap-2">
                            <FileText className="size-4 shrink-0 text-primary" />
                            <div className="min-w-0">
                              <div className="truncate font-medium text-foreground">{m.title}</div>
                              <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                                <span className="uppercase">{m.kind}</span>
                                {m.pageCount > 0 && (
                                  <span>
                                    · {t("reviewStudio.pagesBadge", { count: m.pageCount })}
                                  </span>
                                )}
                                <span>
                                  ·{" "}
                                  {t(`import.status.${m.parseStatus}`, {
                                    defaultValue: m.parseStatus,
                                  })}
                                </span>
                              </div>
                            </div>
                          </div>
                          <div className="flex shrink-0 items-center gap-1">
                            <Link
                              to={`/reader/${m.id}`}
                              className={buttonVariants({ variant: "ghost", size: "sm" })}
                            >
                              {t("import.openMaterial")}
                            </Link>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              data-testid={`review-studio-delete-material-${m.id}`}
                              aria-label={t("reviewStudio.removeMaterial")}
                              disabled={deleteMaterialMut.isPending}
                              onClick={() => deleteMaterialMut.mutate(m.id)}
                              className="size-7 text-muted-foreground hover:text-destructive"
                            >
                              <Trash2 className="size-3.5" />
                            </Button>
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Step 2: Inline Smart Skill Recommendation & Review Document Generator */}
      <Card data-testid="review-studio-generator-card" className="min-w-0">
        <CardHeader className="space-y-1.5">
          <div className="flex items-center gap-2">
            <Badge className="border-primary/40 bg-primary/10 text-primary">
              {t("reviewStudio.step2Badge")}
            </Badge>
            <CardTitle className="flex items-center gap-1.5 text-base">
              <Sparkles className="size-4 text-primary" />
              {t("reviewStudio.step2Title")}
            </CardTitle>
          </div>
          <CardDescription>{t("reviewStudio.step2Desc")}</CardDescription>
        </CardHeader>

        <CardContent>
          {!effectiveCourseId || readyMaterials.length === 0 ? (
            <div
              data-testid="review-studio-generator-empty"
              className="rounded-xl border border-dashed border-border bg-muted/20 px-4 py-8 text-center text-sm text-muted-foreground"
            >
              {t("reviewStudio.waitingForImport")}
            </div>
          ) : (
            <ReviewDocGeneratorForm
              active
              layout="inline"
              scopeKind="course"
              scopeId={effectiveCourseId}
              materials={materials}
              onTaskStarted={() => {
                void qc.invalidateQueries({
                  queryKey: ["artifacts", "review-studio", effectiveCourseId],
                });
              }}
            />
          )}
        </CardContent>
      </Card>

      {/* Step 3: Generated Review Documents (Preview & Export) */}
      <Card data-testid="review-studio-artifacts-card" className="min-w-0">
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <Badge className="border-primary/40 bg-primary/10 text-primary">
                {t("reviewStudio.step3Badge")}
              </Badge>
              <CardTitle className="text-base">{t("reviewStudio.step3Title")}</CardTitle>
            </div>
            <CardDescription>{t("reviewStudio.step3Desc")}</CardDescription>
          </div>
          {activeArtifactSummary && (
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="review-studio-export-btn"
                onClick={() => setExportOpen(true)}
              >
                <Download className="size-3.5" />
                {t("reviewStudio.exportDoc")}
              </Button>
              <Link
                to={`/artifacts/${activeArtifactSummary.id}`}
                data-testid="review-studio-open-full"
                className={buttonVariants({ variant: "outline", size: "sm" })}
              >
                <ExternalLink className="size-3.5" />
                {t("review.cram.openFull")}
              </Link>
            </div>
          )}
        </CardHeader>

        <CardContent className="space-y-4">
          {reviewArtifacts.length === 0 ? (
            <div
              data-testid="review-studio-artifacts-empty"
              className="rounded-xl border border-dashed border-border bg-muted/20 px-4 py-6 text-center text-xs text-muted-foreground"
            >
              {t("reviewStudio.noArtifactsYet")}
            </div>
          ) : (
            <>
              <div className="flex flex-wrap gap-2">
                {reviewArtifacts.map((art) => {
                  const selected = art.id === activeArtifactId;
                  return (
                    <button
                      key={art.id}
                      type="button"
                      data-testid={`review-studio-artifact-${art.id}`}
                      aria-pressed={selected}
                      onClick={() => setSelectedArtifactId(art.id)}
                      className={cn(
                        "max-w-full rounded-xl border px-3 py-1.5 text-xs font-medium [overflow-wrap:anywhere] transition-colors",
                        selected
                          ? "ks-glass-pill border-primary bg-primary/10 text-primary"
                          : "ks-glass-surface text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {art.title}
                    </button>
                  );
                })}
              </div>

              {artifactDetailQuery.isLoading ? (
                <div className="flex items-center gap-2 py-6 text-xs text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" />
                  <span>{t("common.loading")}</span>
                </div>
              ) : artifactDetailQuery.data ? (
                <div
                  data-testid="review-studio-artifact-preview"
                  className={cn(
                    "min-w-0 overflow-hidden rounded-xl border border-border bg-background/70 p-4 transition-opacity duration-150",
                    artifactDetailQuery.isPlaceholderData && "opacity-75",
                  )}
                >
                  <DocRenderer
                    content={artifactDetailQuery.data.contentMd}
                    citations={artifactDetailQuery.data.citations}
                    autoResolveCitations
                    theme={resolvedTheme}
                    onNavigateCitation={handleNavigateCitation}
                  />
                </div>
              ) : null}
            </>
          )}
        </CardContent>
      </Card>

      {activeArtifactSummary && (
        <ExportModal
          isOpen={exportOpen}
          onClose={() => setExportOpen(false)}
          artifacts={reviewArtifacts}
        />
      )}
    </div>
  );
}
