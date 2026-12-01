import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowLeft, BookOpen, ExternalLink, FileText, Trash2 } from "lucide-react";
import { Link, useNavigate, useParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { SearchPanel } from "@/components/SearchPanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";

export function CourseDetailPage() {
  const { courseId } = useParams<{ courseId: string }>();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t } = useTranslation();
  const errorText = useErrorText();

  const [moveTargets, setMoveTargets] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);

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
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.materialDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["plans"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const course = coursesQuery.data?.find((c) => c.id === courseId);
  const otherCourses = (coursesQuery.data ?? []).filter((c) => c.id !== courseId);
  const materials = materialsQuery.data ?? [];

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

      <PageHeader title={course.title} description={course.description ?? undefined} />

      <MaterialImportPanel courseId={course.id} />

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
        <section className="space-y-3 lg:col-span-2">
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
                  <Card key={m.id} data-testid={`material-card-${m.id}`}>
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
                            onClick={() => {
                              if (
                                window.confirm(
                                  t("courses.deleteMaterialConfirm", { title: m.title }),
                                )
                              ) {
                                deleteMutation.mutate(m.id);
                              }
                            }}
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

        <aside className="rounded-xl border border-border bg-card p-4">
          <SearchPanel
            courseId={course.id}
            onSelectHit={(hit) => navigate(`/reader/${hit.materialId}?page=${hit.pageStart}`)}
          />
        </aside>
      </div>
    </div>
  );
}
