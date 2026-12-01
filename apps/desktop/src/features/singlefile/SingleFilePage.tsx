import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, ArrowRightLeft, ExternalLink, FileText, FolderUp, Trash2 } from "lucide-react";
import { Link, useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";

export function SingleFilePage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const errorText = useErrorText();

  const [promoting, setPromoting] = useState<Material | null>(null);
  const [promoteTitle, setPromoteTitle] = useState("");
  const [promoteDesc, setPromoteDesc] = useState("");
  const [moveTargets, setMoveTargets] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);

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
        qc.invalidateQueries({ queryKey: ["courses"] }),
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
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["plans"] }),
      ]);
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

  return (
    <div className="space-y-6">
      <PageHeader title={t("files.title")} description={t("files.desc")} />

      <MaterialImportPanel courseId={null} />

      {actionError && (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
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
                        onClick={() => {
                          if (window.confirm(t("courses.deleteMaterialConfirm", { title: m.title }))) {
                            deleteMutation.mutate(m.id);
                          }
                        }}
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
    </div>
  );
}
