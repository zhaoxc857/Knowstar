import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, ExternalLink, FileCode2, Sparkles, Trash2 } from "lucide-react";
import { Link } from "react-router";
import { useSkillNames } from "@/features/skills/useSkillCatalog";
import { languageLabel } from "@/i18n";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { ExportModal } from "@/components/ExportModal";
import { InteractiveStudioModal } from "@/components/InteractiveStudioModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type ArtifactSummary } from "@/lib/ipc";
import { invalidateAfterArtifactMutation } from "@/lib/learningCacheSync";

export interface ArtifactsPanelProps {
  courseId?: string;
  materialId?: string;
  planId?: string;
}

export function ArtifactsPanel({
  courseId,
  materialId,
  planId,
}: ArtifactsPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const [actionError, setActionError] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [exportTargets, setExportTargets] = useState<ArtifactSummary[] | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<ArtifactSummary | null>(null);
  const [studioOpen, setStudioOpen] = useState(false);

  const effectiveCourseId = planId || materialId ? null : (courseId ?? null);

  const artifactsQuery = useQuery({
    queryKey: [
      "artifacts",
      { courseId: effectiveCourseId, materialId: materialId ?? null, planId: planId ?? null },
    ],
    queryFn: async () =>
      (await api.artifactsList({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
      })) ?? [],
  });

  const skillNames = useSkillNames(!!artifactsQuery.data?.length);
  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.artifactDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await invalidateAfterArtifactMutation(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  if (artifactsQuery.isLoading) {
    return (
      <div className="py-10 text-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (artifactsQuery.error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
        {errorText(artifactsQuery.error)}
      </div>
    );
  }

  const artifacts = artifactsQuery.data ?? [];
  const validSelectedIds = selectedIds.filter((id) =>
    artifacts.some((a) => a.id === id),
  );
  const selectedArtifacts = artifacts.filter((a) =>
    validSelectedIds.includes(a.id),
  );
  const hasMultiInteractive =
    selectedArtifacts.length > 1 &&
    selectedArtifacts.some((a) => a.outputType === "interactive_html");
  const allSelected =
    artifacts.length > 0 && validSelectedIds.length === artifacts.length;
  const dateFmt = new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "medium",
    timeStyle: "short",
  });

  const toggleSelected = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const toggleSelectAll = () => {
    if (allSelected) {
      setSelectedIds([]);
    } else {
      setSelectedIds(artifacts.map((a) => a.id));
    }
  };

  return (
    <div className="space-y-4" data-testid="artifacts-panel">
      <div className="flex flex-wrap items-center justify-end gap-2">
        <Button
          type="button"
          size="sm"
          variant="outline"
          data-testid="artifacts-create-interactive-btn"
          onClick={() => setStudioOpen(true)}
        >
          <Sparkles className="size-3.5 text-primary" />
          {t("interactive.studio")}
        </Button>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError}
        </div>
      )}

      {artifacts.length === 0 ? (
        <EmptyState
          icon={FileCode2}
          title={t("artifacts.empty")}
          description={t("artifacts.emptyDesc")}
        />
      ) : (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/30 px-3 py-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              data-testid="artifacts-select-all"
              onClick={toggleSelectAll}
            >
              {allSelected ? t("export.deselectAll") : t("export.selectAll")}
            </Button>
            <div className="flex flex-wrap items-center gap-2">
              {hasMultiInteractive && (
                <span
                  data-testid="artifacts-multi-interactive-hint"
                  className="text-xs text-amber-600 dark:text-amber-400"
                >
                  {t("artifacts.interactiveBatchHint", {
                    defaultValue: "Interactive HTML artifacts can only be exported individually.",
                  })}
                </span>
              )}
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="artifacts-export-selected-btn"
                disabled={validSelectedIds.length === 0 || hasMultiInteractive}
                onClick={() => {
                  if (hasMultiInteractive) return;
                  setExportTargets(selectedArtifacts);
                }}
              >
                <Download className="size-3.5" />
                {t("export.exportSelected", { count: validSelectedIds.length })}
              </Button>
            </div>
          </div>

          {artifacts.map((art: ArtifactSummary) => {
            const isSelected = validSelectedIds.includes(art.id);
            return (
              <Card key={art.id} data-testid={`artifact-card-${art.id}`}>
                <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3 py-4">
                  <div className="flex min-w-0 flex-[1_1_18rem] items-start gap-3">
                    <input
                      type="checkbox"
                      data-testid={`artifact-select-${art.id}`}
                      aria-label={t("export.selectArtifact", {
                        title: art.title,
                      })}
                      checked={isSelected}
                      onChange={() => toggleSelected(art.id)}
                      className="mt-1 size-4 shrink-0 rounded border-input accent-primary"
                    />
                    <div className="min-w-0 space-y-1.5">
                      <CardTitle className="truncate text-base">
                        {art.title}
                      </CardTitle>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge className="max-w-full bg-muted"><span className="truncate" title={art.skillId}>{skillNames.get(art.skillId) ?? art.skillId}</span></Badge>
                        {art.outputType === "interactive_html" && (
                          <Badge
                            data-testid={`artifact-interactive-badge-${art.id}`}
                            className="border-primary/40 bg-primary/10 text-primary"
                          >
                            {t("interactive.badge")}
                          </Badge>
                        )}
                        {art.detailTier && (
                          <Badge className="border-primary/40 bg-primary/10 text-primary">
                            {t(`generate.detailTiers.${art.detailTier}`, {
                              defaultValue: art.detailTier,
                            })}
                          </Badge>
                        )}
                        <Badge className="bg-muted">{languageLabel(art.outLang)}</Badge>
                        <span className="text-xs text-muted-foreground">
                          {dateFmt.format(new Date(art.createdAt))}
                        </span>
                      </div>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      data-testid={`artifact-export-${art.id}`}
                      onClick={() => setExportTargets([art])}
                    >
                      <Download className="size-3.5" />
                      {t("export.action")}
                    </Button>
                    <Link
                      to={`/artifacts/${art.id}`}
                      className={buttonVariants({ size: "sm" })}
                    >
                      <ExternalLink className="size-3.5" />
                      {t("artifacts.view")}
                    </Link>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      aria-label={t("common.delete")}
                      disabled={deleteMutation.isPending}
                      onClick={() => setConfirmDelete(art)}
                    >
                      <Trash2 className="size-4 text-destructive" />
                    </Button>
                  </div>
                </CardHeader>
              </Card>
            );
          })}
        </div>
      )}

      <ExportModal
        isOpen={Boolean(exportTargets && exportTargets.length > 0)}
        onClose={() => setExportTargets(null)}
        artifacts={exportTargets ?? []}
        availableFormats={
          exportTargets &&
          exportTargets.length === 1 &&
          exportTargets[0].outputType === "interactive_html"
            ? ["html"]
            : undefined
        }
      />

      <InteractiveStudioModal
        isOpen={studioOpen}
        onClose={() => setStudioOpen(false)}
        courseId={effectiveCourseId ?? undefined}
        materialId={materialId}
        planId={planId}
      />

      <ConfirmModal
        isOpen={Boolean(confirmDelete)}
        title={t("common.delete")}
        description={
          confirmDelete
            ? t("artifacts.deleteConfirm", { title: confirmDelete.title })
            : ""
        }
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDelete(null)}
        onConfirm={() => {
          if (!confirmDelete) return;
          deleteMutation.mutate(confirmDelete.id, {
            onSettled: () => setConfirmDelete(null),
          });
        }}
      />
    </div>
  );
}
