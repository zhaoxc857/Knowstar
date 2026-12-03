import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, Download, Sparkles, Trash2 } from "lucide-react";
import { useLocation, useNavigate, useParams } from "react-router";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

export function ArtifactDetailPage() {
  const { artifactId } = useParams<{ artifactId: string }>();
  const location = useLocation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const openTutor = useTutorDrawerStore((s) => s.openTutor);
  const [actionError, setActionError] = useState<string | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);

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
      await qc.invalidateQueries({ queryKey: ["artifacts"] });
      const s = artifactQuery.data?.summary;
      const fallback = s?.planId
        ? `/plans/${s.planId}?tab=artifacts`
        : s?.courseId
          ? `/courses/${s.courseId}?tab=artifacts`
          : "/";
      handleBack(fallback);
    },
    onError: (err) => setActionError(errorText(err)),
  });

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
  const fallbackRoute = summary.planId
    ? `/plans/${summary.planId}?tab=artifacts`
    : summary.courseId
      ? `/courses/${summary.courseId}?tab=artifacts`
      : "/";
  const citationCount = Object.keys(citations ?? {}).length;
  const dateFmt = new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "medium",
    timeStyle: "short",
  });

  return (
    <div className="space-y-5" data-testid="artifact-detail-page">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <Button type="button" variant="ghost" size="sm" onClick={() => handleBack(fallbackRoute)}>
          <ArrowLeft className="size-4" />
          {t("common.back")}
        </Button>
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="artifact-ask-tutor-btn"
            onClick={() =>
              openTutor({
                scopeType: summary.planId
                  ? "plan"
                  : summary.courseId
                    ? "course"
                    : summary.materialId
                      ? "material"
                      : "global",
                scopeId:
                  summary.planId ?? summary.courseId ?? summary.materialId ?? null,
                materialId: summary.materialId,
                artifactId: summary.id,
                label: summary.title,
              })
            }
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

      <div className="space-y-2">
        <h1 className="text-2xl font-semibold tracking-tight">{summary.title}</h1>
        <div className="flex flex-wrap items-center gap-2">
          <Badge className="bg-muted">{summary.skillId}</Badge>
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
          <span className="text-xs text-muted-foreground">
            {dateFmt.format(new Date(summary.createdAt))}
          </span>
        </div>
      </div>

      <Card>
        <CardContent className="p-6">
          <DocRenderer content={contentMd} citations={citations} />
        </CardContent>
      </Card>

      <ExportModal
        isOpen={exportOpen}
        onClose={() => setExportOpen(false)}
        artifacts={[summary]}
      />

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
    </div>
  );
}
