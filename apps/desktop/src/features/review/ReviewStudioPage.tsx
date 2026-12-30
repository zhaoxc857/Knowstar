import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpen,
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
import { StudyDocument } from "@/components/StudyDocument";
import { GuidePractice } from "@/components/review/GuideQuestion";
import { ReviewCoverage, ReviewVersion } from "@/components/review/ReviewSourceBlock";
import { useReviewPublication, useReviewReading } from "@/components/review/reviewMeta";
import { ConfirmModal } from "@/components/ConfirmModal";
import { ExportModal } from "@/components/ExportModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorForm } from "@/components/ReviewDocGeneratorForm";
import { PageHeader } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import { GuideInspector } from "@/features/artifacts/GuideInspector";
import { useErrorText } from "@/lib/errors";
import { api, type ArtifactSummary, type Material, type ResolvedChunk } from "@/lib/ipc";
import { invalidateAfterMaterialOrCourseMutation } from "@/lib/learningCacheSync";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { duplicateMaterialNumbers } from "@/lib/materialLabels";
import { cn } from "@/lib/utils";
import { ReviewSprint } from "./ReviewSprint";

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

// A learner may come here just for a sprint. Mount the long document once
// when its preview enters the viewport. Keep drafts mounted after scrolling
// away and restore a reader bookmark immediately on return from a source.
function PreviewBody({ immediate, children }: { immediate: boolean; children: ReactNode }) {
  const { t } = useTranslation();
  const entry = useRef<HTMLDivElement>(null);
  const [reached, setReached] = useState(immediate || typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const element = entry.current;
    if (reached || !element) return;
    const observer = new IntersectionObserver(items => {
      if (items.some(item => item.isIntersecting)) setReached(true);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [reached]);
  if (reached) return children;
  return (
    <div ref={entry}>
      <Button type="button" size="sm" variant="outline" onClick={() => setReached(true)}>
        <BookOpen aria-hidden />
        {t("tasks.actions.openArtifact")}
      </Button>
    </div>
  );
}

function LoadFeedback({ query }: {
  query: { error: unknown; isLoading: boolean; isFetching: boolean; refetch: () => Promise<unknown> };
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  if (query.isLoading) return <p role="status" className="ks-hint">{t("common.loading")}</p>;
  if (!query.error) return null;
  return (
    <div role="alert" className="flex flex-wrap items-center gap-2 text-sm text-destructive">
      <span className="min-w-0 [overflow-wrap:anywhere]">{errorText(query.error)}</span>
      <Button type="button" variant="outline" size="sm" disabled={query.isFetching} onClick={() => void query.refetch()}>
        {t("common.retry")}
      </Button>
    </div>
  );
}

export function ReviewStudioPage() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const reading = useReviewReading();
  const { resolvedTheme } = useSettings();

  const [mode, setMode] = useState<"new" | "existing">("new");
  const [modeExplicit, setModeExplicit] = useState(false);
  const [newTopicName, setNewTopicName] = useState("");
  const [selectedCourseId, setSelectedCourseId] = useState<string>(reading.bookmark?.courseId ?? "");
  const [exportTargets, setExportTargets] = useState<ArtifactSummary[]>([]);
  const [deleteId, setDeleteId] = useState<string | null>(null);
  const [hasImportedInSession, setHasImportedInSession] = useState(false);
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
  // Reset local input only on deliberate switches. A new topic receives its
  // course id mid-import and must keep listening to the original batch.
  const [importSession, setImportSession] = useState(0);
  // The panel captures this render's callback before it scans a folder.
  // Keep that revision alongside the latest intent, even while scanning.
  const [topicRevision, setTopicRevision] = useState(0);
  const latestRevision = useRef(0);
  const advanceTopic = () => {
    const revision = ++latestRevision.current;
    setTopicRevision(revision);
    return revision;
  };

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

  const reviewScope = { courseId: effectiveCourseId, planId: null };

  const materialsQuery = useQuery({
    queryKey: ["materials", "course", effectiveCourseId],
    queryFn: async () =>
      effectiveCourseId ? ((await api.materialList({ courseId: effectiveCourseId })) ?? []) : [],
    enabled: Boolean(effectiveCourseId),
  });

  const materials = useMemo(() => materialsQuery.data ?? [], [materialsQuery.data]);
  const materialNumbers = useMemo(() => duplicateMaterialNumbers(materials), [materials]);
  const materialName = (m: Material) => {
    const number = materialNumbers.get(m.id);
    return number ? m.title + " · #" + number : m.title;
  };
  const pendingDelete = materials.find((m) => m.id === deleteId);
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

  const publication = useReviewPublication(reviewArtifacts, reading.bookmark?.artifactId);
  const { activeId: activeArtifactId, detail } = publication;
  const review = reading.context(activeArtifactId, detail);

  const switchDestination = () => {
    advanceTopic();
    setImportSession((value) => value + 1);
    setHasImportedInSession(false);
    setUserExpanded(null);
    publication.reset();
  };

  const handleNavigateCitation = useCallback(
    (chunk: ResolvedChunk) => {
      void navigate(`/reader/${chunk.materialId}?page=${chunk.pageStart}`);
    },
    [navigate],
  );

  const deleteMaterialMut = useMutation({
    mutationFn: (materialId: string) => api.materialDelete(materialId),
    onSuccess: async (_, materialId) => {
      materialImportQueue(qc).forgetMaterial(materialId);
      await invalidateAfterMaterialOrCourseMutation(qc);
    },
  });

  const handleBeforeBatchImport = async (
    paths: string[],
    sourceDir?: string | null,
  ): Promise<string | null> => {
    const current = topicRevision === latestRevision.current;
    if (current) {
      setHasImportedInSession(true);
      setUserExpanded(true);
      setModeExplicit(true);
    }
    if (effectiveCourseId) return effectiveCourseId;
    const revision = current ? advanceTopic() : topicRevision;
    const title = deriveWorkspaceTitle(
      newTopicName,
      paths,
      sourceDir,
      t("reviewStudio.defaultTopicName"),
    );
    const created = await api.courseCreate(title, null);
    await invalidateAfterMaterialOrCourseMutation(qc);
    // The batch still belongs to its original course if the learner has
    // changed destinations or started writing the next topic in the meantime.
    if (revision !== latestRevision.current) return created.id;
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

  const generatorHeading = useRef<HTMLDivElement>(null);
  const documentsHeading = useRef<HTMLDivElement>(null);
  const activeArtifactSummary = reviewArtifacts.find((a) => a.id === activeArtifactId) ?? null;

  return (
    <div data-testid="review-studio-page" className="@container/studio min-w-0 space-y-4">
      <LearningSpaceTabs activeTab="reviewStudio" />
      <PageHeader
        title={t("reviewStudio.title")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {reviewArtifacts.length > 0 && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                title={t("reviewStudio.step3Title")}
                onClick={() => {
                  documentsHeading.current?.scrollIntoView({ block: "start" });
                  documentsHeading.current?.focus({ preventScroll: true });
                }}
              >
                <FileText className="size-3.5" />
                <span className="sr-only @min-[570px]/studio:not-sr-only">
                  {t("reviewStudio.viewDocs", { count: reviewArtifacts.length })}
                </span>
                <span aria-hidden className="@min-[570px]/studio:hidden">{reviewArtifacts.length}</span>
              </Button>
            )}
            <Link
              to="/courses"
              title={t("reviewStudio.manageCourses")}
              aria-label={t("reviewStudio.manageCourses")}
              className={buttonVariants({ variant: "outline", size: "sm" })}
            >
              <BookOpen className="size-3.5" />
              <span className="hidden @min-[760px]/studio:inline">{t("reviewStudio.manageCourses")}</span>
            </Link>
            <Link
              to="/skills"
              title={t("skills.manageLink")}
              aria-label={t("skills.manageLink")}
              className={buttonVariants({ variant: "outline", size: "sm" })}
            >
              <Puzzle className="size-3.5" />
              <span className="hidden @min-[760px]/studio:inline">{t("skills.manageLink")}</span>
            </Link>
          </div>
        }
      />

      {/* Step 1: One-click multi-file / folder import & workspace selector */}
      <section data-testid="review-studio-import-card" className="min-w-0 space-y-2.5 border-y border-foreground/10 py-3">
        <header className="space-y-1">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <h3 className="flex flex-wrap items-baseline gap-x-2 font-semibold">
              <span className="text-sm text-primary">{t("reviewStudio.step1Badge")}</span>
              {t("reviewStudio.step1Title")}
            </h3>
            <div className="inline-flex max-w-full flex-wrap gap-1">
              <button
                type="button"
                data-testid="review-studio-mode-new"
                aria-pressed={mode === "new"}
                onClick={() => {
                  if (mode !== "new") switchDestination();
                  setModeExplicit(true);
                  setMode("new");
                  setUserExpanded(true);
                }}
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium transition-colors",
                  mode === "new"
                    ? "bg-primary/12 text-primary"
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
                  if (mode !== "existing") switchDestination();
                  setModeExplicit(true);
                  setMode("existing");
                  if (!selectedCourseId && courses[0]) {
                    setSelectedCourseId(courses[0].id);
                  }
                }}
                className={cn(
                  "inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-45",
                  mode === "existing"
                    ? "bg-primary/12 text-primary"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <BookOpen className="size-3.5" />
                {t("reviewStudio.modeExisting")}
              </button>
            </div>
          </div>
          {mode === "new" && <p className="ks-hint">{t("reviewStudio.step1Desc")}</p>}
        </header>

        <div className="space-y-3">
          <LoadFeedback query={coursesQuery} />
          {mode === "new" ? (
            <div className="space-y-1.5">
              <Label htmlFor="review-studio-new-topic">
                {t("reviewStudio.newTopicLabel")}
              </Label>
              <Input
                id="review-studio-new-topic"
                data-testid="review-studio-new-name-input"
                value={newTopicName}
                onChange={(e) => {
                  advanceTopic();
                  setModeExplicit(true);
                  setNewTopicName(e.target.value);
                }}
                placeholder={t("reviewStudio.newTopicPlaceholder")}
              />
              {coursesQuery.isSuccess && courses.length === 0 && (
                <p className="text-xs text-muted-foreground">
                  {t("reviewStudio.noCoursesYet")}
                </p>
              )}
            </div>
          ) : (
            <div className="flex items-center gap-2">
              <div className="min-w-0 flex-1">
                <Label className="sr-only" htmlFor="review-studio-course-select">
                  {t("reviewStudio.selectCourseLabel")}
                </Label>
                <Select
                  id="review-studio-course-select"
                  data-testid="review-studio-course-select"
                  value={effectiveCourseId ?? ""}
                  onChange={(e) => {
                    switchDestination();
                    setSelectedCourseId(e.target.value);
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
                  title={t("reviewStudio.openCourse")}
                  aria-label={t("reviewStudio.openCourse")}
                  className={buttonVariants({ variant: "outline", size: "sm" })}
                >
                  <ExternalLink className="size-3.5" />
                  <span className="hidden @min-[450px]/studio:inline">{t("reviewStudio.openCourse")}</span>
                </Link>
              )}
            </div>
          )}

          {effectiveCourseId && (
            <ReviewSprint key={effectiveCourseId} scope={reviewScope} />
          )}

          <div
            data-testid="review-studio-import-capsule"
            data-collapsed={isCollapsed ? "true" : "false"}
            onDragEnter={() => setUserExpanded(true)}
            onDragOver={() => setUserExpanded(true)}
          >
            {materials.length > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex min-w-0 items-center gap-2.5">
                  <div className="shrink-0 text-primary">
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
                  key={importSession}
                  courseId={effectiveCourseId}
                  prominentActions
                  onBeforeBatchImport={handleBeforeBatchImport}
                  onImported={() => {
                    setHasImportedInSession(true);
                    setUserExpanded((prev) => (prev === false ? true : prev));
                  }}
                  onBatchComplete={handleBatchComplete}
                  generateReviewLabel={t("import.generateCourseGuide")}
                  onGenerateReviewDoc={() => {
                    generatorHeading.current?.focus({ preventScroll: true });
                    generatorHeading.current?.scrollIntoView?.({ block: "start" });
                  }}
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
                              <div className="truncate font-medium text-foreground" title={materialName(m)}>{materialName(m)}</div>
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
                              aria-label={t("common.delete") + " · " + materialName(m)}
                              title={t("common.delete") + " · " + materialName(m)}
                              disabled={deleteMaterialMut.isPending}
                              onClick={() => {
                                deleteMaterialMut.reset();
                                setDeleteId(m.id);
                              }}
                              className="size-7 text-muted-foreground hover:text-destructive"
                            >
                              <Trash2 className="size-3.5" />
                            </Button>
                          </div>
                        </div>
                      ))}
                    </div>
                    {deleteMaterialMut.isError && materials.some((m) => m.id === deleteMaterialMut.variables) && (
                      <p role="alert" className="text-sm text-destructive [overflow-wrap:anywhere]">
                        {errorText(deleteMaterialMut.error)}
                      </p>
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* Step 2: Inline Review Document Generator */}
      {materials.length > 0 && <LoadFeedback query={materialsQuery} />}
      {!effectiveCourseId || materials.length === 0 ? (
        <section data-testid="review-studio-generator-card" className="min-w-0 space-y-1">
          <h3 className="flex flex-wrap items-baseline gap-x-2 font-semibold">
            <span className="text-sm text-primary">{t("reviewStudio.step2Badge")}</span>
            {t("reviewStudio.step2Title")}
          </h3>
          {materialsQuery.isLoading || materialsQuery.isError ? (
            <LoadFeedback query={materialsQuery} />
          ) : (
            <p data-testid="review-studio-generator-empty" className="ks-hint">
              {t("reviewStudio.waitingForImport")}
            </p>
          )}
        </section>
      ) : (
        <Card data-testid="review-studio-generator-card" className="min-w-0">
          <CardHeader className="space-y-1.5">
            <div ref={generatorHeading} tabIndex={-1} className="flex scroll-mt-4 items-center gap-2">
              <Badge className="border-primary/40 bg-primary/10 text-primary">
                {t("reviewStudio.step2Badge")}
              </Badge>
              <CardTitle className="flex items-center gap-1.5 text-base">
                <Sparkles className="size-4 text-primary" />
                {t("reviewStudio.step2Title")}
              </CardTitle>
            </div>
          </CardHeader>

          <CardContent>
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
          </CardContent>
        </Card>
      )}

      {/* Step 3: Generated Review Documents (Preview & Export) */}
      {reviewArtifacts.length > 0 && <LoadFeedback query={artifactsQuery} />}
      {reviewArtifacts.length === 0 ? (
        <section data-testid="review-studio-artifacts-card" className="min-w-0 space-y-1">
          <h3 className="flex flex-wrap items-baseline gap-x-2 font-semibold">
            <span className="text-sm text-primary">{t("reviewStudio.step3Badge")}</span>
            {t("reviewStudio.step3Title")}
          </h3>
          {artifactsQuery.isLoading || artifactsQuery.isError ? (
            <LoadFeedback query={artifactsQuery} />
          ) : (
            <p data-testid="review-studio-artifacts-empty" className="ks-hint">
              {t("reviewStudio.noArtifactsYet")}
            </p>
          )}
        </section>
      ) : (
        <Card data-testid="review-studio-artifacts-card" className="min-w-0">
          <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
            <div ref={documentsHeading} tabIndex={-1} className="flex scroll-mt-4 items-center gap-2">
              <Badge className="border-primary/40 bg-primary/10 text-primary">
                {t("reviewStudio.step3Badge")}
              </Badge>
              <CardTitle className="text-base">{t("reviewStudio.step3Title")}</CardTitle>
            </div>
            {activeArtifactSummary && (
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="review-studio-export-btn"
                  disabled={publication.pending}
                  onClick={() => setExportTargets([activeArtifactSummary])}
                >
                  <Download className="size-3.5" />
                  {t("reviewStudio.exportDoc")}
                </Button>
                {reviewArtifacts.length > 1 && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid="review-studio-export-all-btn"
                    title={t("reviewStudio.exportAllHint")}
                    disabled={publication.pending}
                    onClick={() => setExportTargets(reviewArtifacts)}
                  >
                    {t("reviewStudio.exportAllDocs", { count: reviewArtifacts.length })}
                  </Button>
                )}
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
            <div className="flex flex-wrap gap-2">
              {reviewArtifacts.map((art, index) => {
                const selected = art.id === activeArtifactId;
                return (
                  <button
                    key={art.id}
                    type="button"
                    data-testid={`review-studio-artifact-${art.id}`}
                    aria-pressed={selected}
                    disabled={publication.pending}
                    onClick={() => publication.select(art)}
                    className={cn(
                      "max-w-full rounded-xl border px-3 py-1.5 text-xs font-medium [overflow-wrap:anywhere] transition-colors",
                      selected
                        ? "ks-glass-pill border-primary bg-primary/10 text-primary"
                        : "ks-glass-surface text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {publication.labels[index]}
                  </button>
                );
              })}
            </div>

            <ReviewVersion review={review} publication={publication} items={reviewArtifacts} />
            {publication.loading ? (
              <div className="flex items-center gap-2 py-6 text-xs text-muted-foreground">
                <Loader2 className="size-4 animate-spin" />
                <span>{t("common.loading")}</span>
              </div>
            ) : detail ? (
              <div
                data-testid="review-studio-artifact-preview"
                className="min-w-0 overflow-clip rounded-xl border border-border bg-background/70 p-4"
              >
                {!review && detail.summary.skillId === "ks.review.study-guide" && (
                  <div className="mb-4">
                    <GuideInspector key={activeArtifactId} artifact={detail} />
                  </div>
                )}
                <ReviewCoverage review={review} />
                <PreviewBody
                  key={activeArtifactId}
                  immediate={detail.contentMd.length < 80_000 || reading.bookmark?.artifactId === activeArtifactId}
                >
                  <StudyDocument
                    summary={detail.summary}
                    review={review}
                    reviewPractice={<GuidePractice summary={detail.summary} />}
                    content={detail.contentMd}
                    citations={detail.citations}
                    autoResolveCitations
                    theme={resolvedTheme}
                    onNavigateCitation={handleNavigateCitation}
                  />
                </PreviewBody>
              </div>
            ) : null}
          </CardContent>
        </Card>
      )}

      {pendingDelete && (
        <ConfirmModal
          isOpen
          title={t("common.delete")}
          description={t("courses.deleteMaterialConfirm", { title: materialName(pendingDelete) })}
          isPending={deleteMaterialMut.isPending}
          onCancel={() => setDeleteId(null)}
          onConfirm={() => deleteMaterialMut.mutate(pendingDelete.id, {
            onSettled: () => setDeleteId(null),
          })}
        />
      )}
      {exportTargets.length > 0 && (
        <ExportModal
          isOpen
          onClose={() => setExportTargets([])}
          artifacts={exportTargets}
        />
      )}
    </div>
  );
}
