import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowRightLeft, BookOpenCheck, ExternalLink, FileText, FolderUp, Sparkles, Trash2 } from "lucide-react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { ArtifactsPanel } from "@/components/ArtifactsPanel";
import { EmptyState, PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { GenerationPanel } from "@/components/GenerationPanel";
import { KnowledgePointsPanel } from "@/components/KnowledgePointsPanel";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { MistakesPanel } from "@/features/mistakes/MistakesPanel";
import { PracticePanel } from "@/features/practice/PracticePanel";
import { PreviewPanel } from "@/features/preview/PreviewPanel";
import { ReviewPanel } from "@/features/review/ReviewPanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material, type QuestionSource } from "@/lib/ipc";
import { cn } from "@/lib/utils";

const SINGLE_FILE_TABS = [
  "files",
  "preview",
  "generate",
  "knowledgePoints",
  "artifacts",
  "practice",
  "mistakes",
  "review",
] as const;
type SingleFileTab = (typeof SINGLE_FILE_TABS)[number];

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

  const updateWorkspaceParams = (updates: Record<string, string | null | undefined>) => {
    const next = new URLSearchParams(searchParams);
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
  const [moveTargets, setMoveTargets] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeleteMaterial, setConfirmDeleteMaterial] = useState<Material | null>(null);
  const [reviewMaterial, setReviewMaterial] = useState<Material | null>(null);
  const [bundleMaterials, setBundleMaterials] = useState<Material[] | null>(null);
  const [bundleTitle, setBundleTitle] = useState("");

  const materialsQuery = useQuery({
    queryKey: ["materials", { onlyImplicit: true }],
    queryFn: () => api.materialList({ onlyImplicit: true }),
  });

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const promoteMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: () => {
      if (!promoting) throw new Error("No material selected");
      return api.coursePromote(promoting.courseId, promoteTitle.trim(), promoteDesc.trim() || null);
    },
    onSuccess: async (course) => {
      setPromoting(null);
      setPromoteTitle("");
      setPromoteDesc("");
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
      ]);
      navigate(`/courses/${course.id}`);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const moveMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: ({ materialId, targetCourseId }: { materialId: string; targetCourseId: string }) =>
      api.materialMoveToCourse(materialId, targetCourseId),
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["material"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["knowledgePoints"] }),
        qc.invalidateQueries({ queryKey: ["artifacts"] }),
        qc.invalidateQueries({ queryKey: ["artifact"] }),
        qc.invalidateQueries({ queryKey: ["questions"] }),
        qc.invalidateQueries({ queryKey: ["question"] }),
        qc.invalidateQueries({ queryKey: ["attempts"] }),
        qc.invalidateQueries({ queryKey: ["mistakes"] }),
        qc.invalidateQueries({ queryKey: ["reviewDueCards"] }),
        qc.invalidateQueries({ queryKey: ["flashcards"] }),
        qc.invalidateQueries({ queryKey: ["knowledgeGraph"] }),
        qc.invalidateQueries({ queryKey: ["prereqCheck"] }),
        qc.invalidateQueries({ queryKey: ["plans"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
        qc.invalidateQueries({ queryKey: ["planDailyTasks"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["homeTodayTasks"] }),
        qc.invalidateQueries({ queryKey: ["tutorSessions"] }),
        qc.invalidateQueries({ queryKey: ["tutorSession"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: (id: string) => api.materialDelete(id),
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["material"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["knowledgePoints"] }),
        qc.invalidateQueries({ queryKey: ["artifacts"] }),
        qc.invalidateQueries({ queryKey: ["artifact"] }),
        qc.invalidateQueries({ queryKey: ["questions"] }),
        qc.invalidateQueries({ queryKey: ["question"] }),
        qc.invalidateQueries({ queryKey: ["attempts"] }),
        qc.invalidateQueries({ queryKey: ["mistakes"] }),
        qc.invalidateQueries({ queryKey: ["reviewDueCards"] }),
        qc.invalidateQueries({ queryKey: ["flashcards"] }),
        qc.invalidateQueries({ queryKey: ["knowledgeGraph"] }),
        qc.invalidateQueries({ queryKey: ["prereqCheck"] }),
        qc.invalidateQueries({ queryKey: ["plans"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
        qc.invalidateQueries({ queryKey: ["planDailyTasks"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["homeTodayTasks"] }),
        qc.invalidateQueries({ queryKey: ["tutorSessions"] }),
        qc.invalidateQueries({ queryKey: ["tutorSession"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const bundleCourseMutation = useMutation({
    onMutate: () => setActionError(null),
    mutationFn: async () => {
      if (!bundleMaterials || bundleMaterials.length === 0) {
        throw new Error("No materials selected to bundle");
      }
      const course = await api.courseCreate(bundleTitle.trim(), null);
      for (const m of bundleMaterials) {
        await api.materialMoveToCourse(m.id, course.id);
      }
      return course;
    },
    onSuccess: async (course) => {
      setBundleMaterials(null);
      setBundleTitle("");
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
      ]);
      navigate(`/courses/${course.id}?openReviewDoc=1`);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const openPromote = (m: Material) => {
    setPromoting(m);
    setPromoteTitle(m.title);
    setPromoteDesc("");
    setActionError(null);
  };

  const handlePromoteSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!promoteTitle.trim()) return;
    promoteMutation.mutate();
  };

  const materials = materialsQuery.data ?? [];
  const courses = coursesQuery.data ?? [];
  const activeMaterial =
    materials.find((m) => m.id === selectedMaterialId) ?? materials[0] ?? null;

  return (
    <div className="space-y-6">
      <PageHeader title={t("files.title")} description={t("files.desc")} />

      <div
        className="ks-glass-surface flex gap-1 overflow-x-auto rounded-2xl border p-1"
        data-testid="single-file-tabs"
      >
        {SINGLE_FILE_TABS.map((key) => (
          <button
            key={key}
            type="button"
            data-testid={`single-file-tab-${key}`}
            onClick={() =>
              updateWorkspaceParams({
                tab: key,
                source: null,
                questionId: null,
                kpId: null,
              })
            }
            className={cn(
              "shrink-0 whitespace-nowrap rounded-xl px-3.5 py-1.5 text-sm transition-all",
              activeTab === key
                ? "ks-glass-pill border font-medium text-foreground"
                : "border border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            {key === "files" ? t("workspace.tabs.files") : t(`workspace.tabs.${key}`)}
          </button>
        ))}
      </div>

      {activeTab === "files" && (
        <>
          <MaterialImportPanel
            courseId={null}
            onGenerateReviewDoc={(batch) => {
              if (batch.length === 1) {
                setReviewMaterial(batch[0]);
              } else if (batch.length > 1) {
                setBundleMaterials(batch);
                setBundleTitle(batch[0].title.replace(/\.[^.]+$/, ""));
                setActionError(null);
              }
            }}
          />

          {bundleMaterials && bundleMaterials.length > 1 && (
            <Card data-testid="bundle-course-review-form">
              <CardHeader>
                <CardTitle className="flex items-center gap-2 text-base">
                  <BookOpenCheck className="size-4 text-primary" />
                  {t("review.studyGuide.bundleModalTitle", { count: bundleMaterials.length })}
                </CardTitle>
                <CardDescription>{t("review.studyGuide.courseBannerDesc")}</CardDescription>
              </CardHeader>
              <CardContent>
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (!bundleTitle.trim() || bundleCourseMutation.isPending) return;
                    bundleCourseMutation.mutate();
                  }}
                  className="space-y-3"
                >
                  <div className="space-y-1.5">
                    <Label htmlFor="bundle-course-title">{t("courses.courseTitle")}</Label>
                    <Input
                      id="bundle-course-title"
                      value={bundleTitle}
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
                      onClick={() => setBundleMaterials(null)}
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
                  <FolderUp className="size-4 text-primary" />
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
                      value={promoteTitle}
                      onChange={(e) => setPromoteTitle(e.target.value)}
                      required
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label htmlFor="promote-desc">{t("courses.courseDesc")}</Label>
                    <Textarea
                      id="promote-desc"
                      rows={2}
                      value={promoteDesc}
                      onChange={(e) => setPromoteDesc(e.target.value)}
                    />
                  </div>
                  <div className="flex items-center gap-2">
                    <Button type="submit" size="sm" disabled={promoteMutation.isPending || !promoteTitle.trim()}>
                      {t("files.promoteConfirm")}
                    </Button>
                    <Button type="button" variant="ghost" size="sm" onClick={() => setPromoting(null)}>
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
              {materials.map((m) => {
                const targetCourseId = moveTargets[m.id] ?? courses[0]?.id ?? "";
                return (
                  <Card key={m.id} data-testid={`standalone-file-${m.id}`}>
                    <CardHeader className="pb-3">
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 space-y-1">
                          <CardTitle className="truncate text-base">{m.title}</CardTitle>
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge className="uppercase">{m.kind}</Badge>
                            <Badge className="bg-muted">{t(`import.status.${m.parseStatus}`)}</Badge>
                            <Badge className="bg-muted">{t("common.pages", { count: m.pageCount })}</Badge>
                            {m.visionSkippedReason && (
                              <Badge className="border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300">
                                <AlertTriangle className="mr-1 size-3" />
                                {t("reader.visionSkippedBadge")}
                              </Badge>
                            )}
                          </div>
                        </div>

                        <div className="flex flex-wrap items-center gap-2">
                          <Link to={`/reader/${m.id}`} className={buttonVariants({ size: "sm" })}>
                            <ExternalLink className="size-3.5" />
                            {t("files.openReader")}
                          </Link>
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            data-testid={`standalone-review-doc-${m.id}`}
                            disabled={m.parseStatus !== "ready"}
                            onClick={() => setReviewMaterial(m)}
                          >
                            <BookOpenCheck className="size-3.5 text-primary" />
                            {t("review.studyGuide.openGenerator")}
                          </Button>
                          <Button
                            type="button"
                            variant="outline"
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
                            variant="outline"
                            size="sm"
                            onClick={() => openPromote(m)}
                          >
                            <FolderUp className="size-3.5" />
                            {t("files.promote")}
                          </Button>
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

                    {courses.length > 0 && (
                      <CardContent className="flex flex-wrap items-center gap-2 pt-0">
                        <Select
                          value={targetCourseId}
                          onChange={(e) =>
                            setMoveTargets((prev) => ({ ...prev, [m.id]: e.target.value }))
                          }
                          aria-label={t("files.moveToCourse")}
                          className="h-8 max-w-xs text-xs"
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
                      </CardContent>
                    )}
                  </Card>
                );
              })}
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
              <div className="ks-glass-chrome flex flex-wrap items-center gap-3 rounded-2xl border p-3">
                <Label htmlFor="standalone-material-select" className="shrink-0 text-xs">
                  {t("files.selectMaterialForWorkspace")}
                </Label>
                <Select
                  id="standalone-material-select"
                  value={activeMaterial?.id ?? ""}
                  onChange={(e) => updateWorkspaceParams({ materialId: e.target.value })}
                  className="max-w-sm"
                >
                  {materials.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.title}
                    </option>
                  ))}
                </Select>
              </div>

              {activeMaterial && activeTab === "preview" && (
                <PreviewPanel
                  key={activeMaterial.id}
                  scopeKind="material"
                  scopeId={activeMaterial.id}
                  materialId={activeMaterial.id}
                  courseId={activeMaterial.courseId}
                  materials={[activeMaterial]}
                  onOpenPractice={(source) =>
                    updateWorkspaceParams({
                      tab: "practice",
                      materialId: activeMaterial.id,
                      source: source ?? null,
                      questionId: null,
                      kpId: null,
                    })
                  }
                />
              )}
              {activeMaterial && activeTab === "generate" && (
                <GenerationPanel
                  key={activeMaterial.id}
                  scopeKind="material"
                  scopeId={activeMaterial.id}
                  materials={[activeMaterial]}
                />
              )}
              {activeMaterial && activeTab === "knowledgePoints" && (
                <KnowledgePointsPanel key={activeMaterial.id} materialId={activeMaterial.id} />
              )}
              {activeMaterial && activeTab === "artifacts" && (
                <ArtifactsPanel key={activeMaterial.id} materialId={activeMaterial.id} />
              )}
              {activeMaterial && activeTab === "practice" && (
                <PracticePanel
                  key={activeMaterial.id}
                  scopeKind="material"
                  scopeId={activeMaterial.id}
                  materialId={activeMaterial.id}
                  courseId={activeMaterial.courseId}
                  materials={[activeMaterial]}
                  initialSource={(searchParams.get("source") as QuestionSource | null) ?? null}
                  initialQuestionId={searchParams.get("questionId")}
                  initialKpId={searchParams.get("kpId")}
                />
              )}
              {activeMaterial && activeTab === "mistakes" && (
                <MistakesPanel
                  key={activeMaterial.id}
                  scopeKind="material"
                  scopeId={activeMaterial.id}
                  materialId={activeMaterial.id}
                  courseId={activeMaterial.courseId}
                  materials={[activeMaterial]}
                  onOpenPractice={(opts) =>
                    updateWorkspaceParams({
                      tab: "practice",
                      materialId: activeMaterial.id,
                      source: opts?.source ?? null,
                      questionId: opts?.questionId ?? null,
                      kpId: null,
                    })
                  }
                />
              )}
              {activeMaterial && activeTab === "review" && (
                <ReviewPanel
                  key={activeMaterial.id}
                  scopeKind="material"
                  scopeId={activeMaterial.id}
                  materialId={activeMaterial.id}
                  courseId={activeMaterial.courseId}
                  materials={[activeMaterial]}
                  onOpenPractice={(opts) =>
                    updateWorkspaceParams({
                      tab: "practice",
                      materialId: activeMaterial.id,
                      kpId: opts?.kpId ?? null,
                      source: null,
                      questionId: null,
                    })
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
