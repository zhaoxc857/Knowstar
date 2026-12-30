import { useMemo, useRef, useState, type FormEvent } from "react";
import { useStore } from "zustand";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowRightLeft,
  BookOpenCheck,
  ChevronDown,
  ChevronUp,
  Ellipsis,
  ExternalLink,
  FileText,
  FolderUp,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import {
  buildPracticeTabSearchParams,
  invalidateMaterialScopeQueries,
  LearningWorkspacePanels,
  LearningWorkspaceTabs,
  SHARED_LEARNING_WORKSPACE_TABS,
  type OpenPracticeOptions,
} from "@/components/learning/LearningWorkspaceTabs";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { MaterialTitle } from "@/components/learning/MaterialTitle";
import { duplicateMaterialNumbers, materialLabel } from "@/lib/materialLabels";
import { api, type Material } from "@/lib/ipc";
import { invalidateAfterMaterialOrCourseMutation } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";

const SINGLE_FILE_TABS = ["files", ...SHARED_LEARNING_WORKSPACE_TABS] as const;
type SingleFileTab = (typeof SINGLE_FILE_TABS)[number];
type FileKindFilter = "all" | "pdf" | "slides" | "docs";

export function SingleFilePage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const qc = useQueryClient();
  const errorText = useErrorText();

  const rawTab = searchParams.get("tab") ?? "";
  const activeTab: SingleFileTab = (SINGLE_FILE_TABS as readonly string[]).includes(rawTab)
    ? (rawTab as SingleFileTab)
    : "files";
  const selectedMaterialId = searchParams.get("materialId") ?? "";
  const reviewCourseIds = activeTab === "review" ? searchParams.getAll("courseId") : [];
  const courseEntry = reviewCourseIds.length > 0 && !searchParams.has("materialId");

  const updateWorkspaceParams = (updates: Record<string, string | null | undefined>) => {
    const next = new URLSearchParams(searchParams);
    next.delete("courseId");
    next.delete("mistakeId");
    next.delete("resume");
    next.delete("retestBatchId");
    for (const [k, v] of Object.entries(updates)) {
      if (v === null || v === undefined || v === "") {
        next.delete(k);
      } else {
        next.set(k, v);
      }
    }
    setSearchParams(next, { replace: true });
  };

  const [promoting, setPromoting] = useState<Material | null>(null);
  const [promoteTitle, setPromoteTitle] = useState("");
  const [promoteDesc, setPromoteDesc] = useState("");
  const [managedId, setManagedId] = useState<string | null>(null);
  const [moveTargets, setMoveTargets] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeleteMaterial, setConfirmDeleteMaterial] = useState<Material | null>(null);
  const [reviewMaterial, setReviewMaterial] = useState<Material | null>(null);
  const queue = materialImportQueue(qc);
  const generation = useStore(queue.workspace, (state) => state.generation);
  const [selection, setSelection] = useState<{ id: number; generation: number; ids: string[] } | null>(null);
  const bundle = selection?.generation === generation ? selection : null;
  const previousRequest = useRef<{ key: string; requestId: string } | null>(null);
  const [bundleTitle, setBundleTitle] = useState("");
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
  const [kindFilter, setKindFilter] = useState<FileKindFilter>("all");

  const removeImportShortcuts = (materialId: string) => {
    queue.forgetMaterial(materialId);
    setSelection((current) => current?.ids.includes(materialId) ? null : current);
    setReviewMaterial((current) => current?.id === materialId ? null : current);
  };

  const materialsQuery = useQuery({
    queryKey: ["materials", { onlyImplicit: true }],
    queryFn: () => api.materialList({ onlyImplicit: true }),
    // A cached standalone file may already have moved to a regular course.
    refetchOnMount: courseEntry ? "always" : undefined,
  });

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const promoteMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: ({ courseId, title, desc }: {
      materialId: string; courseId: string; title: string; desc: string | null;
    }) => api.coursePromote(courseId, title, desc),
    onSuccess: async (course, { materialId }) => {
      removeImportShortcuts(materialId);
      setPromoting(null);
      setPromoteTitle("");
      setPromoteDesc("");
      setActionError(null);
      await invalidateAfterMaterialOrCourseMutation(qc);
      navigate(`/courses/${course.id}`);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const moveMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: ({ materialId, targetCourseId }: { materialId: string; targetCourseId: string }) =>
      api.materialMoveToCourse(materialId, targetCourseId),
    onSuccess: async (_, { materialId }) => {
      removeImportShortcuts(materialId);
      setActionError(null);
      await invalidateMaterialScopeQueries(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: (id: string) => api.materialDelete(id),
    onSuccess: async (_, materialId) => {
      removeImportShortcuts(materialId);
      setActionError(null);
      await invalidateMaterialScopeQueries(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const bundleCourseMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: async ({ batchId, request }: {
      batchId: number;
      request: Parameters<typeof api.reviewBundleCreate>[0];
    }) => {
      let courseId: string | null = null;
      try {
        const course = await api.reviewBundleCreate(request);
        courseId = course.id;
        return course;
      } finally {
        queue.endBundle(batchId, courseId);
      }
    },
    onSuccess: async (course) => {
      setSelection(null);
      setBundleTitle("");
      setActionError(null);
      await invalidateAfterMaterialOrCourseMutation(qc);
      if (generation === queue.workspace.getState().generation) {
        navigate(`/courses/${course.id}?openReviewDoc=1`);
      }
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const submitBundle = (event: FormEvent) => {
    event.preventDefault();
    const title = bundleTitle.trim();
    if (!bundle || !title || bundleCourseMutation.isPending) return;
    const current = queue.batches.getState().find((b) => b.id === bundle.id);
    if (current?.bundling) return;
    const materialIds = current?.ready.map((m) => m.id).sort();
    if (!materialIds || JSON.stringify(bundle.ids) !== JSON.stringify(materialIds)) {
      setSelection(null);
      setActionError(t("reviewV1.bundleChanged"));
      return;
    }
    const key = JSON.stringify([generation, title, materialIds]);
    if (previousRequest.current?.key !== key) {
      previousRequest.current = { key, requestId: crypto.randomUUID() };
    }
    if (!queue.beginBundle(bundle.id)) {
      setActionError(t("reviewV1.bundleChanged"));
      return;
    }
    bundleCourseMutation.mutate({
      batchId: bundle.id,
      request: { requestId: previousRequest.current.requestId, title, materialIds },
    });
  };

  const openPromote = (m: Material) => {
    if (promoteMutation.isPending || promoting?.id === m.id) return;
    setPromoting(m);
    setPromoteTitle(m.title);
    setPromoteDesc("");
    setActionError(null);
  };

  const handlePromoteSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!promoting || !promoteTitle.trim() || promoteMutation.isPending) return;
    promoteMutation.mutate({
      materialId: promoting.id,
      courseId: promoting.courseId,
      title: promoteTitle.trim(),
      desc: promoteDesc.trim() || null,
    });
  };

  const materials = useMemo(() => materialsQuery.data ?? [], [materialsQuery.data]);
  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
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
      : readyMaterials.length > 0 && userExpanded !== true;

  const filteredMaterials = useMemo(() => {
    if (kindFilter === "all") return materials;
    return materials.filter((m) => {
      const k = m.kind.toLowerCase();
      if (kindFilter === "pdf") return k === "pdf";
      if (kindFilter === "slides") return k === "pptx" || k === "ppt";
      return k !== "pdf" && k !== "pptx" && k !== "ppt";
    });
  }, [kindFilter, materials]);

  const numbers = duplicateMaterialNumbers(materials);
  // Older cards without a material source can only be read through their own
  // implicit course. An ambiguous link must not fall back to the first file.
  const courseMatches = courseEntry && materialsQuery.isFetchedAfterMount
    && reviewCourseIds.length === 1 && reviewCourseIds[0]
    ? materials.filter((m) => m.courseId === reviewCourseIds[0])
    : [];
  const courseMaterial = courseMatches.length === 1 ? courseMatches[0] : undefined;
  const activeMaterial = selectedMaterialId
    ? materials.find((m) => m.id === selectedMaterialId)
    : reviewCourseIds.length ? courseMaterial : materials[0];

  return (
    <div className="@container/files min-w-0 space-y-4">
      <LearningSpaceTabs activeTab="files" />
      <PageHeader title={t("files.title")} description={materials.length ? undefined : t("files.desc")} />

      <LearningWorkspaceTabs
        tabs={SINGLE_FILE_TABS}
        activeTab={activeTab}
        onSelectTab={(key) =>
          updateWorkspaceParams({
            tab: key,
            materialId: selectedMaterialId || (key !== "files" ? activeMaterial?.id : null),
            source: null,
            questionId: null,
            kpId: null,
          })
        }
        containerTestId="single-file-tabs"
        tabTestIdPrefix="single-file-tab"
      />

      {activeTab === "files" && (
        <>
          <div
            data-testid="single-file-import-capsule"
            data-collapsed={isCollapsed ? "true" : "false"}
            onDragEnter={() => setUserExpanded(true)}
            onDragOver={() => setUserExpanded(true)}
          >
            {materials.length > 0 && (
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex min-w-0 items-center gap-2.5">
                  <div className="shrink-0 text-primary-text">
                    <FileText className="size-4" />
                  </div>
                  <span className="truncate text-sm font-medium text-foreground tabular-nums">
                    {t("files.capsule.readySummary", {
                      ready: readyMaterials.length,
                      total: materials.length,
                      pages: totalPages,
                      defaultValue:
                        "已就绪 {{ready}} / {{total}} 份单文件资料 · 共 {{pages}} 页",
                    })}
                  </span>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="single-file-import-toggle"
                  aria-expanded={!isCollapsed}
                  onClick={() => setUserExpanded(isCollapsed)}
                  className="shrink-0"
                >
                  {isCollapsed ? (
                    <>
                      <ChevronDown className="size-3.5" />
                      {t("files.capsule.expandImport", { defaultValue: "展开导入" })}
                    </>
                  ) : (
                    <>
                      <ChevronUp className="size-3.5" />
                      {t("files.capsule.collapseImport", { defaultValue: "收起导入" })}
                    </>
                  )}
                </Button>
              </div>
            )}

            <div
              onDragEnter={() => setUserExpanded(true)}
              onDragOver={() => setUserExpanded(true)}
              onFocusCapture={() => setUserExpanded(true)}
              onChangeCapture={() => setUserExpanded(true)}
              className={cn(
                "grid transition-[grid-template-rows,opacity] duration-200",
                isCollapsed
                  ? "grid-rows-[0fr] opacity-0 pointer-events-none"
                  : cn("grid-rows-[1fr] opacity-100", materials.length > 0 && "mt-3"),
              )}
            >
              <div className="min-h-0 overflow-hidden">
                <MaterialImportPanel
                  courseId={null}
                  onBatchComplete={() => setUserExpanded(true)}
                  onGenerateReviewDoc={(batch, id) => {
                    if (batch.length === 1) {
                      setReviewMaterial(batch[0]);
                    } else if (batch.length > 1) {
                      setSelection({ id, generation, ids: batch.map((m) => m.id).sort() });
                      setBundleTitle(batch[0].title.replace(/\.[^.]+$/, ""));
                      setActionError(null);
                    }
                  }}
                />
              </div>
            </div>
          </div>

          {bundle && bundle.ids.length > 1 && (
            <Card data-testid="bundle-course-review-form">
              <CardHeader>
                <CardTitle className="flex items-center gap-2 text-base">
                  <BookOpenCheck className="size-4 text-primary-text" />
                  {t("review.studyGuide.bundleModalTitle", { count: bundle.ids.length })}
                </CardTitle>
                <CardDescription>{t("review.studyGuide.courseBannerDesc")}</CardDescription>
              </CardHeader>
              <CardContent>
                <form
                  onSubmit={submitBundle}
                  className="space-y-3"
                >
                  <div className="space-y-1.5">
                    <Label htmlFor="bundle-course-title">{t("courses.courseTitle")}</Label>
                    <Input
                      id="bundle-course-title"
                      value={bundleTitle}
                      disabled={bundleCourseMutation.isPending}
                      onChange={(e) => setBundleTitle(e.target.value)}
                      placeholder={t("review.studyGuide.bundleCourseNamePlaceholder")}
                      required
                    />
                  </div>
                  <div className="flex items-center gap-2">
                    <Button
                      type="submit"
                      size="sm"
                      data-testid="bundle-course-review-confirm"
                      disabled={bundleCourseMutation.isPending || !bundleTitle.trim()}
                    >
                      <Sparkles className="size-3.5" />
                      {bundleCourseMutation.isPending
                        ? t("review.studyGuide.bundling")
                        : t("review.studyGuide.bundleConfirm")}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={bundleCourseMutation.isPending}
                      onClick={() => setSelection(null)}
                    >
                      {t("common.cancel")}
                    </Button>
                  </div>
                </form>
              </CardContent>
            </Card>
          )}

          {actionError && (
            <div
              role="alert"
              data-testid="single-file-action-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
            >
              {actionError}
            </div>
          )}

          {promoting && (
            <Card data-testid="promote-course-form">
              <CardHeader>
                <CardTitle className="flex items-center gap-2 text-base">
                  <FolderUp className="size-4 text-primary-text" />
                  {t("files.promoteTitle")}
                </CardTitle>
                <CardDescription>{t("files.promoteDesc")}</CardDescription>
              </CardHeader>
              <CardContent>
                <form onSubmit={handlePromoteSubmit} className="space-y-3">
                  <div className="space-y-1.5">
                    <Label htmlFor="promote-title">{t("courses.courseTitle")}</Label>
                    <Input
                      id="promote-title"
                      disabled={promoteMutation.isPending}
                      value={promoteTitle}
                      onChange={(e) => setPromoteTitle(e.target.value)}
                      required
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label htmlFor="promote-desc">{t("courses.courseDesc")}</Label>
                    <Textarea
                      id="promote-desc"
                      disabled={promoteMutation.isPending}
                      rows={2}
                      value={promoteDesc}
                      onChange={(e) => setPromoteDesc(e.target.value)}
                    />
                  </div>
                  <div className="flex items-center gap-2">
                    <Button type="submit" size="sm" disabled={promoteMutation.isPending || !promoteTitle.trim()}>
                      {t("files.promoteConfirm")}
                    </Button>
                    <Button type="button" variant="ghost" size="sm" disabled={promoteMutation.isPending} onClick={() => setPromoting(null)}>
                      {t("common.cancel")}
                    </Button>
                  </div>
                </form>
              </CardContent>
            </Card>
          )}

          {materialsQuery.isLoading ? (
            <div className="py-12 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
          ) : materialsQuery.error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
              {errorText(materialsQuery.error)}
            </div>
          ) : materials.length === 0 ? (
            <EmptyState
              icon={FileText}
              title={t("files.empty")}
              description={t("files.emptyDesc")}
            />
          ) : (
            <div className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div
                  data-testid="single-file-kind-filters"
                  className="inline-flex flex-wrap items-center gap-1"
                >
                  {(
                    [
                      {
                        id: "all",
                        label: t("files.filters.all", { defaultValue: "全部格式" }),
                      },
                      {
                        id: "pdf",
                        label: t("files.filters.pdf", { defaultValue: "PDF" }),
                      },
                      {
                        id: "slides",
                        label: t("files.filters.slides", { defaultValue: "课件 PPT" }),
                      },
                      {
                        id: "docs",
                        label: t("files.filters.docs", { defaultValue: "文档与笔记" }),
                      },
                    ] as const
                  ).map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      data-testid={`single-file-filter-${item.id}`}
                      aria-pressed={kindFilter === item.id}
                      onClick={() => { setKindFilter(item.id); setManagedId(null); }}
                      className={cn(
                        "rounded-full px-3.5 py-2 text-xs font-medium transition-colors",
                        kindFilter === item.id
                          ? "bg-primary/12 text-primary-text"
                          : "text-foreground/75 hover:bg-foreground/5 hover:text-foreground",
                      )}
                    >
                      {item.label}
                    </button>
                  ))}
                </div>
              </div>

              {filteredMaterials.length === 0 ? (
                <div className="flex flex-wrap items-center justify-center gap-x-3 gap-y-2 py-4 text-center">
                  <FileText className="size-5 text-primary/70" />
                  <p className="ks-prompt-title">{t("files.empty")}</p>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setKindFilter("all")}
                  >
                    {t("files.filters.all", { defaultValue: "全部格式" })}
                  </Button>
                </div>
              ) : (
                filteredMaterials.map((m) => {
                  const targetCourseId = moveTargets[m.id] ?? courses[0]?.id ?? "";
                  return (
                    <Card
                      key={m.id}
                      variant="flat"
                      data-testid={`standalone-file-${m.id}`}
                      className="min-w-0"
                      onKeyDown={(event) => {
                        if (event.key === "Escape" && managedId === m.id && !event.defaultPrevented) {
                          setManagedId(null);
                          document.getElementById(`standalone-manage-${m.id}`)?.focus();
                        }
                      }}
                    >
                      <CardHeader className="p-3">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="min-w-0 flex-[1_1_12rem] space-y-1">
                            <MaterialTitle material={m} number={numbers.get(m.id)} />
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-xs font-medium uppercase">{m.kind}</span>
                              <span className="text-xs text-muted-foreground">{t(`import.status.${m.parseStatus}`)}</span>
                              <span className="text-xs text-muted-foreground">{t("common.pages", { count: m.pageCount })}</span>
                              {m.visionSkippedReason && (
                                <Badge className="border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300">
                                  <AlertTriangle className="mr-1 size-3" />
                                  {t("reader.visionSkippedBadge")}
                                </Badge>
                              )}
                            </div>
                          </div>

                          <div className="flex flex-wrap items-center gap-2">
                            <Link to={`/reader/${m.id}`} aria-label={t("files.openReader")} title={t("files.openReader")} className={buttonVariants({ variant: "secondary", size: "sm" })}>
                              <ExternalLink className="size-3.5" />
                              <span className="hidden @min-[630px]/files:inline">{t("files.openReader")}</span>
                            </Link>
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              aria-label={t("review.studyGuide.openGenerator")}
                              title={t("review.studyGuide.openGenerator")}
                              data-testid={`standalone-review-doc-${m.id}`}
                              disabled={m.parseStatus !== "ready"}
                              onClick={() => setReviewMaterial(m)}
                            >
                              <BookOpenCheck className="size-3.5 text-muted-foreground" />
                              <span className="hidden @min-[720px]/files:inline">{t("review.studyGuide.openGenerator")}</span>
                            </Button>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              title={t("courses.manageMaterial")}
                              aria-label={t("courses.manageMaterial")}
                              id={`standalone-manage-${m.id}`}
                              data-testid={`standalone-manage-${m.id}`}
                              aria-expanded={managedId === m.id}
                              aria-controls={managedId === m.id ? `standalone-actions-${m.id}` : undefined}
                              onClick={() => setManagedId(managedId === m.id ? null : m.id)}
                            >
                              <Ellipsis />
                            </Button>
                          </div>
                        </div>
                      </CardHeader>

                      {managedId === m.id && (
                        <CardContent id={`standalone-actions-${m.id}`} className="flex flex-wrap items-center gap-2 border-t p-3">
                          {courses.length > 0 && (
                            <>
                              <Select
                                value={targetCourseId}
                                onChange={(e) =>
                                  setMoveTargets((prev) => ({ ...prev, [m.id]: e.target.value }))
                                }
                                aria-label={t("files.moveToCourse")}
                                className="h-8 min-w-0 max-w-xs flex-[1_1_10rem] text-sm"
                              >
                                {courses.map((c) => (
                                  <option key={c.id} value={c.id}>
                                    {c.title}
                                  </option>
                                ))}
                              </Select>
                              <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                disabled={!targetCourseId || moveMutation.isPending}
                                onClick={() =>
                                  moveMutation.mutate({ materialId: m.id, targetCourseId })
                                }
                              >
                                <ArrowRightLeft className="size-3.5" />
                                {t("files.moveAction")}
                              </Button>
                            </>
                          )}
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() =>
                              updateWorkspaceParams({
                                tab: "generate",
                                materialId: m.id,
                                source: null,
                                questionId: null,
                                kpId: null,
                              })
                            }
                          >
                            <Sparkles className="size-3.5" />
                            {t("workspace.tabs.generate")}
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            disabled={promoteMutation.isPending}
                            onClick={() => openPromote(m)}
                          >
                            <FolderUp className="size-3.5" />
                            {t("files.promote")}
                          </Button>
                          <Button
                            type="button"
                            variant="destructiveGhost"
                            size="icon"
                            aria-label={t("common.delete")}
                            disabled={deleteMutation.isPending}
                            onClick={() => setConfirmDeleteMaterial(m)}
                          >
                            <Trash2 className="size-4" />
                          </Button>
                        </CardContent>
                      )}
                    </Card>
                  );
                })
              )}
            </div>
          )}
        </>
      )}

      {activeTab !== "files" && (
        <div className="space-y-4">
          {materialsQuery.isLoading ? (
            <div className="py-12 text-center text-sm text-muted-foreground">
              {t("common.loading")}
            </div>
          ) : materialsQuery.error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
              {errorText(materialsQuery.error)}
            </div>
          ) : materials.length === 0 ? (
            <EmptyState
              icon={FileText}
              title={t("files.empty")}
              description={t("files.emptyDesc")}
            />
          ) : (
            <>
              <div className="flex flex-wrap items-center gap-3">
                <Label htmlFor="standalone-material-select" className="shrink-0 text-xs">
                  {t("files.selectMaterialForWorkspace")}
                </Label>
                <Select
                  id="standalone-material-select"
                  value={activeMaterial?.id ?? ""}
                  onChange={(e) => updateWorkspaceParams({
                    materialId: e.target.value, source: null, questionId: null, kpId: null,
                  })}
                  className="max-w-sm"
                >
                  {!activeMaterial && <option value="" disabled>{t("courses.chooseAnotherFile")}</option>}
                  {materials.map((m) => (
                    <option key={m.id} value={m.id}>
                      {materialLabel(m, numbers, t("common.pages", { count: m.pageCount }))}
                    </option>
                  ))}
                </Select>
              </div>

              {activeMaterial && (
                <LearningWorkspacePanels
                  activeTab={activeTab}
                  scopeKind={courseMaterial ? "course" : "material"}
                  scopeId={courseMaterial?.courseId ?? activeMaterial.id}
                  materialId={activeMaterial.id}
                  courseId={activeMaterial.courseId}
                  materials={[activeMaterial]}
                  searchParams={searchParams}
                  panelKey={courseMaterial ? "course:" + courseMaterial.courseId : activeMaterial.id}
                  onOpenPractice={(opts?: OpenPracticeOptions) =>
                    setSearchParams(
                      buildPracticeTabSearchParams(opts, { materialId: activeMaterial.id }),
                      { replace: true },
                    )
                  }
                />
              )}
            </>
          )}
        </div>
      )}

      <ReviewDocGeneratorModal
        isOpen={Boolean(reviewMaterial)}
        onClose={() => setReviewMaterial(null)}
        scopeKind="material"
        scopeId={reviewMaterial?.id ?? ""}
        scopeLabel={reviewMaterial?.title ?? ""}
        materials={reviewMaterial ? [reviewMaterial] : []}
      />

      <ConfirmModal
        isOpen={Boolean(confirmDeleteMaterial)}
        title={t("common.delete")}
        description={
          confirmDeleteMaterial
            ? t("courses.deleteMaterialConfirm", { title: confirmDeleteMaterial.title })
            : ""
        }
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeleteMaterial(null)}
        onConfirm={() => {
          if (!confirmDeleteMaterial) return;
          deleteMutation.mutate(confirmDeleteMaterial.id, {
            onSettled: () => setConfirmDeleteMaterial(null),
          });
        }}
      />
    </div>
  );
}
