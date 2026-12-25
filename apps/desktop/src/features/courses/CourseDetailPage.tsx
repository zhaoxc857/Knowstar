import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowLeft, BookOpen, BookOpenCheck, Ellipsis, ExternalLink, FileText, Search, Sparkles, Trash2 } from "lucide-react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import {
  buildPracticeTabSearchParams,
  invalidateMaterialScopeQueries,
  LearningWorkspacePanels,
  LearningWorkspaceTabs,
  SHARED_LEARNING_WORKSPACE_TABS,
  type OpenPracticeOptions,
} from "@/components/learning/LearningWorkspaceTabs";
import { MaterialTitle } from "@/components/learning/MaterialTitle";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { SearchPanel } from "@/components/SearchPanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader } from "@/components/ui/card";
import { Label, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { duplicateMaterialNumbers, materialLabel } from "@/lib/materialLabels";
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

  const [managedId, setManagedId] = useState<string | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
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
  const numbers = duplicateMaterialNumbers(materials);
  const selectedId = searchParams.get("materialId") ?? "";
  const selected = readyMaterials.find((m) => m.id === selectedId);
  const unavailable = Boolean(selectedId && !selected);
  const scopeKind = selected ? "material" : "course";
  const scopedMaterials = selected ? [selected] : materials;
  const selectScope = (tab: CourseTab, materialId: string) => {
    setSearchParams(materialId ? { tab, materialId } : { tab }, { replace: true });
  };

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
    <div className="@container/course min-w-0 space-y-4">
      <div className="ks-glass-header-plinth ks-glass-chrome flex flex-wrap items-center justify-between gap-3 rounded-2xl border px-4 py-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <Link
            to="/courses"
            aria-label={t("courses.backToCourses")}
            title={t("courses.backToCourses")}
            className={buttonVariants({ variant: "outline", size: "icon", className: "shrink-0" })}
          >
            <ArrowLeft />
          </Link>
          <div className="min-w-0">
            <h1 className="line-clamp-2 text-xl font-semibold tracking-tight [overflow-wrap:anywhere]" title={course.title}>
              {course.title}
            </h1>
            {activeTab === "materials" && course.description && (
              <p className="mt-1 line-clamp-2 text-sm text-muted-foreground [overflow-wrap:anywhere]" title={course.description}>
                {course.description}
              </p>
            )}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="course-generate-review-doc-btn"
            title={t("review.studyGuide.ctaButton")}
            aria-label={t("review.studyGuide.ctaButton")}
            disabled={unavailable || readyMaterials.length === 0}
            onClick={() => setReviewModalOpen(true)}
          >
            <BookOpenCheck className="text-primary" />
            <span className="hidden @min-[720px]/course:inline">{t("review.studyGuide.ctaButton")}</span>
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="course-ask-tutor-btn"
            title={t("tutor.askAction")}
            aria-label={t("tutor.askAction")}
            disabled={unavailable}
            onClick={() => openTutor(selected
              ? { scopeType: "material", scopeId: selected.id, materialId: selected.id, label: selected.title }
              : { scopeType: "course", scopeId: course.id, label: course.title })}
          >
            <Sparkles className="text-primary" />
            <span className="hidden @min-[720px]/course:inline">{t("tutor.askAction")}</span>
          </Button>
        </div>
      </div>

      <LearningWorkspaceTabs
        tabs={COURSE_TABS}
        activeTab={activeTab}
        onSelectTab={(key) => selectScope(key, selectedId)}
        containerTestId="course-detail-tabs"
        tabTestIdPrefix="course-tab"
      />

      {(activeTab !== "materials" || selectedId) && (
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Label htmlFor="course-material-select" className="shrink-0 text-muted-foreground">
            {t("courses.studyScope")}
          </Label>
          <Select
            id="course-material-select"
            className="min-w-0 max-w-lg flex-[1_1_13rem] truncate"
            value={selectedId}
            onChange={(e) => selectScope(activeTab, e.target.value)}
          >
            <option value="">{t("courses.wholeCourse")}</option>
            {unavailable && !materials.some((m) => m.id === selectedId) && (
              <option value={selectedId} disabled>{t("courses.chooseAnotherFile")}</option>
            )}
            {materials.map((m) => (
              <option key={m.id} value={m.id} disabled={m.parseStatus !== "ready"}>
                {materialLabel(m, numbers, t("common.pages", { count: m.pageCount }))}
                {m.parseStatus !== "ready" && " · " + t("import.status." + m.parseStatus)}
              </option>
            ))}
          </Select>
          {unavailable && <span role="alert" className="text-sm text-destructive">{t("courses.unavailableMaterial")}</span>}
        </div>
      )}

      {activeTab === "materials" && (
        <>
          <MaterialImportPanel key={course.id} courseId={course.id} compact prominentActions />

          {actionError && (
            <div
              role="alert"
              data-testid="course-detail-action-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
            >
              {actionError}
            </div>
          )}

          <div className="flex items-center justify-between gap-2">
            <h2 className="flex flex-wrap items-center gap-2 text-base font-semibold">
              {t("courses.materialsTitle")}
              <span className="text-sm font-normal text-muted-foreground tabular-nums">
                {t("courses.materialCount", { count: materials.length })}
              </span>
            </h2>
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="@min-[860px]/course:hidden"
              onClick={() => setSearchOpen(!searchOpen)}
              aria-controls="course-search-panel"
              aria-expanded={searchOpen}
            >
              <Search />
              {t("search.title")}
            </Button>
          </div>
          <div className="grid items-start gap-4 @min-[860px]/course:grid-cols-[minmax(0,1fr)_19rem]">
            <section className="min-w-0">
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
                        <CardHeader className="p-4">
                          <div className="flex flex-wrap items-center justify-between gap-3">
                            <div className="min-w-0 flex-[1_1_13rem] space-y-1.5">
                              <MaterialTitle material={m} number={numbers.get(m.id)} />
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

                            <div className="flex flex-wrap items-center gap-1.5">
                              <Button
                                type="button"
                                size="sm"
                                variant="secondary"
                                disabled={m.parseStatus !== "ready"}
                                onClick={() => selectScope("preview", m.id)}
                              >
                                <BookOpen />
                                {t("courses.studyFile")}
                              </Button>
                              <Link
                                to={`/reader/${m.id}`}
                                aria-label={t("courses.openReader")}
                                title={t("courses.openReader")}
                                className={buttonVariants({ variant: "outline", size: "sm" })}
                              >
                                <ExternalLink className="size-3.5" />
                                <span className="hidden @min-[600px]/course:inline">{t("courses.openReader")}</span>
                              </Link>
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label={t("courses.manageMaterial")}
                                title={t("courses.manageMaterial")}
                                data-testid={`material-manage-${m.id}`}
                                aria-expanded={managedId === m.id}
                                aria-controls={managedId === m.id ? `material-actions-${m.id}` : undefined}
                                onClick={() => setManagedId(managedId === m.id ? null : m.id)}
                              >
                                <Ellipsis />
                              </Button>
                            </div>
                          </div>
                        </CardHeader>

                        {managedId === m.id && (
                          <CardContent id={`material-actions-${m.id}`} className="flex flex-wrap items-center gap-2 border-t p-3">
                            {otherCourses.length > 0 && (
                              <>
                                <Select
                                  value={targetId}
                                  onChange={(e) =>
                                    setMoveTargets((prev) => ({ ...prev, [m.id]: e.target.value }))
                                  }
                                  aria-label={t("courses.moveToCourse")}
                                  className="h-8 min-w-0 flex-[1_1_10rem] text-sm"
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
                              </>
                            )}
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              className="ml-auto text-destructive"
                              aria-label={t("common.delete")}
                              disabled={deleteMutation.isPending}
                              onClick={() => setConfirmDeleteMaterial(m)}
                            >
                              <Trash2 />
                              {t("common.delete")}
                            </Button>
                          </CardContent>
                        )}
                      </Card>
                    );
                  })}
                </div>
              )}
            </section>

            <aside
              id="course-search-panel"
              className={`ks-glass-chrome order-first min-w-0 rounded-2xl border p-4 @min-[860px]/course:order-last @min-[860px]/course:block ${searchOpen ? "" : "hidden"}`}
            >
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

      {!unavailable && (
        <>
          <LearningWorkspacePanels
            activeTab={activeTab}
            panelKey={scopeKind + ":" + (selected?.id ?? course.id)}
            scopeKind={scopeKind}
            scopeId={selected?.id ?? course.id}
            courseId={course.id}
            materialId={selected?.id}
            materials={scopedMaterials}
            searchParams={searchParams}
            onOpenPractice={(opts?: OpenPracticeOptions) => {
              setSearchParams(buildPracticeTabSearchParams(opts, { materialId: selected?.id }), { replace: true });
            }}
          />

          <ReviewDocGeneratorModal
            isOpen={reviewModalOpen}
            onClose={() => setReviewModalOpen(false)}
            scopeKind={scopeKind}
            scopeId={selected?.id ?? course.id}
            scopeLabel={selected?.title ?? course.title}
            materials={scopedMaterials}
          />
        </>
      )}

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
