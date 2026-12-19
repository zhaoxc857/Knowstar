import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowLeft, BookOpen, BookOpenCheck, ExternalLink, FileText, Sparkles, Trash2 } from "lucide-react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import {
  invalidateMaterialScopeQueries,
  LearningWorkspacePanels,
  LearningWorkspaceTabs,
  SHARED_LEARNING_WORKSPACE_TABS,
  type OpenPracticeOptions,
} from "@/components/learning/LearningWorkspaceTabs";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { SearchPanel } from "@/components/SearchPanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

const COURSE_TABS = ["materials", ...SHARED_LEARNING_WORKSPACE_TABS] as const;
type CourseTab = (typeof COURSE_TABS)[number];

export function CourseDetailPage() {
  const { courseId } = useParams<{ courseId: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t } = useTranslation();
  const errorText = useErrorText();
  const openTutor = useTutorDrawerStore((s) => s.openTutor);

  const rawTab = searchParams.get("tab") ?? "";
  const activeTab: CourseTab = (COURSE_TABS as readonly string[]).includes(rawTab)
    ? (rawTab as CourseTab)
    : "materials";

  const [moveTargets, setMoveTargets] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeleteMaterial, setConfirmDeleteMaterial] = useState<Material | null>(null);
  const [reviewModalOpen, setReviewModalOpen] = useState(false);

  const openReviewDocParam = searchParams.get("openReviewDoc") === "1";
  useEffect(() => {
    if (!openReviewDocParam) return;
    setReviewModalOpen(true);
    const next = new URLSearchParams(searchParams);
    next.delete("openReviewDoc");
    setSearchParams(next, { replace: true });
  }, [openReviewDocParam, searchParams, setSearchParams]);

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", { courseId }],
    queryFn: () => api.materialList({ courseId }),
    enabled: Boolean(courseId),
  });

  const moveMutation = useMutation({
    mutationFn: ({ materialId, targetCourseId }: { materialId: string; targetCourseId: string }) =>
      api.materialMoveToCourse(materialId, targetCourseId),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await invalidateMaterialScopeQueries(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.materialDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await invalidateMaterialScopeQueries(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const course = coursesQuery.data?.find((c) => c.id === courseId);
  const otherCourses = (coursesQuery.data ?? []).filter((c) => c.id !== courseId);
  const materials = materialsQuery.data ?? [];
  const readyMaterials = materials.filter((m) => m.parseStatus === "ready");

  if (coursesQuery.isLoading || materialsQuery.isLoading) {
    return <div className="py-12 text-center text-sm text-muted-foreground">{t("common.loading")}</div>;
  }

  if (coursesQuery.error || materialsQuery.error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
        {errorText(coursesQuery.error ?? materialsQuery.error)}
      </div>
    );
  }

  if (!course) {
    return (
      <div className="space-y-4">
        <Link to="/courses" className={buttonVariants({ variant: "ghost", size: "sm" })}>
          <ArrowLeft className="size-4" />
          {t("courses.backToCourses")}
        </Link>
        <EmptyState icon={BookOpen} title={t("courses.notFound")} description="" />
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <div>
        <Link to="/courses" className={buttonVariants({ variant: "ghost", size: "sm" })}>
          <ArrowLeft className="size-4" />
          {t("courses.backToCourses")}
        </Link>
      </div>

      <PageHeader
        title={course.title}
        description={course.description ?? undefined}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              data-testid="course-generate-review-doc-btn"
              disabled={readyMaterials.length === 0}
              onClick={() => setReviewModalOpen(true)}
            >
              <BookOpenCheck className="size-3.5" />
              {t("review.studyGuide.ctaButton")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="course-ask-tutor-btn"
              onClick={() =>
                openTutor({
                  scopeType: "course",
                  scopeId: course.id,
                  label: course.title,
                })
              }
            >
              <Sparkles className="size-3.5 text-primary" />
              {t("tutor.askAction")}
            </Button>
          </div>
        }
      />

      <LearningWorkspaceTabs
        tabs={COURSE_TABS}
        activeTab={activeTab}
        onSelectTab={(key) => setSearchParams({ tab: key }, { replace: true })}
        containerTestId="course-detail-tabs"
        tabTestIdPrefix="course-tab"
      />

      {activeTab === "materials" && (
        <>
          <MaterialImportPanel
            courseId={course.id}
            onGenerateReviewDoc={() => setReviewModalOpen(true)}
          />

          {readyMaterials.length > 0 && (
            <div
              data-testid="course-review-doc-banner"
              className="ks-glass-chrome flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-primary/25 px-4 py-3"
            >
              <div className="min-w-0 space-y-0.5">
                <div className="flex items-center gap-2 text-sm font-semibold text-foreground">
                  <BookOpenCheck className="size-4 shrink-0 text-primary" />
                  <span>
                    {t("review.studyGuide.courseBannerTitle", { count: readyMaterials.length })}
                  </span>
                </div>
                <p className="text-xs text-muted-foreground">
                  {t("review.studyGuide.courseBannerDesc")}
                </p>
              </div>
              <Button
                type="button"
                size="sm"
                data-testid="course-banner-generate-review-btn"
                onClick={() => setReviewModalOpen(true)}
                className="shrink-0"
              >
                <Sparkles className="size-3.5" />
                {t("review.studyGuide.ctaButton")}
              </Button>
            </div>
          )}

          {actionError && (
            <div
              role="alert"
              data-testid="course-detail-action-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
            >
              {actionError}
            </div>
          )}

          <div className="grid gap-6 lg:grid-cols-3">
            <section className="min-w-0 space-y-3 lg:col-span-2">
              <h2 className="text-base font-semibold">{t("courses.materialsTitle")}</h2>

              {materials.length === 0 ? (
                <EmptyState
                  icon={FileText}
                  title={t("courses.noMaterials")}
                  description={t("courses.noMaterialsDesc")}
                />
              ) : (
                <div className="space-y-3">
                  {materials.map((m: Material) => {
                    const targetId = moveTargets[m.id] ?? otherCourses[0]?.id ?? "";
                    return (
                      <Card key={m.id} data-testid={`material-card-${m.id}`} className="min-w-0">
                        <CardHeader className="pb-3">
                          <div className="flex flex-wrap items-start justify-between gap-2">
                            <div className="min-w-0 space-y-1">
                              <CardTitle className="truncate text-base">{m.title}</CardTitle>
                              <div className="flex flex-wrap items-center gap-1.5">
                                <Badge className="uppercase">{m.kind}</Badge>
                                <Badge className="bg-muted">
                                  {t(`import.status.${m.parseStatus}`)}
                                </Badge>
                                <Badge className="bg-muted">
                                  {t("common.pages", { count: m.pageCount })}
                                </Badge>
                                {m.visionSkippedReason && (
                                  <Badge className="border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300">
                                    <AlertTriangle className="mr-1 size-3" />
                                    {t("reader.visionSkippedBadge")}
                                  </Badge>
                                )}
                              </div>
                            </div>

                            <div className="flex items-center gap-1.5">
                              <Link
                                to={`/reader/${m.id}`}
                                className={buttonVariants({ size: "sm" })}
                              >
                                <ExternalLink className="size-3.5" />
                                {t("courses.openReader")}
                              </Link>
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label={t("common.delete")}
                                disabled={deleteMutation.isPending}
                                onClick={() => setConfirmDeleteMaterial(m)}
                              >
                                <Trash2 className="size-4 text-destructive" />
                              </Button>
                            </div>
                          </div>
                        </CardHeader>

                        {otherCourses.length > 0 && (
                          <CardContent className="flex flex-wrap items-center gap-2 pt-0">
                            <Select
                              value={targetId}
                              onChange={(e) =>
                                setMoveTargets((prev) => ({ ...prev, [m.id]: e.target.value }))
                              }
                              aria-label={t("courses.moveToCourse")}
                              className="h-8 max-w-xs text-xs"
                            >
                              {otherCourses.map((oc) => (
                                <option key={oc.id} value={oc.id}>
                                  {oc.title}
                                </option>
                              ))}
                            </Select>
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              disabled={!targetId || moveMutation.isPending}
                              onClick={() =>
                                moveMutation.mutate({ materialId: m.id, targetCourseId: targetId })
                              }
                            >
                              {t("courses.moveToCourse")}
                            </Button>
                          </CardContent>
                        )}
                      </Card>
                    );
                  })}
                </div>
              )}
            </section>

            <aside className="ks-glass-chrome min-w-0 rounded-2xl border p-4">
              <SearchPanel
                courseId={course.id}
                onSelectHit={(hit) =>
                  navigate(
                    `/reader/${hit.materialId}?page=${Math.max(1, hit.pageStart)}&chunkId=${encodeURIComponent(hit.chunkId)}`,
                  )
                }
              />
            </aside>
          </div>
        </>
      )}

      <LearningWorkspacePanels
        activeTab={activeTab}
        scopeKind="course"
        scopeId={course.id}
        courseId={course.id}
        materials={materials}
        searchParams={searchParams}
        onOpenPractice={(opts?: OpenPracticeOptions) => {
          const next: Record<string, string> = { tab: "practice" };
          if (opts?.source) next.source = opts.source;
          if (opts?.questionId) next.questionId = opts.questionId;
          if (opts?.kpId) next.kpId = opts.kpId;
          setSearchParams(next, { replace: true });
        }}
      />

      <ReviewDocGeneratorModal
        isOpen={reviewModalOpen}
        onClose={() => setReviewModalOpen(false)}
        scopeKind="course"
        scopeId={course.id}
        scopeLabel={course.title}
        materials={materials}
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
