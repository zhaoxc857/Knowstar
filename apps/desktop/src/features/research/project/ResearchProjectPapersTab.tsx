import { BookOpen, Download, ExternalLink, Loader2, Plus, ShieldCheck, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { EmptyState } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { openExternalPaperUrl } from "@/lib/external";
import type { PaperView, ProjectPaperRole } from "@/lib/ipc";
import {
  formatPaperByline,
  getPaperPdfBadgeState,
  sanitizeHttpPaperUrl,
} from "@/lib/researchFormatters";
import { cn } from "@/lib/utils";
import { ROLES } from "./types";

interface ResearchProjectPapersTabProps {
  projectId: string;
  projectPapers: readonly PaperView[];
  availableToAdd: readonly PaperView[];
  addLibraryPaperId: string;
  addRole: ProjectPaperRole;
  paperRoles: Record<string, ProjectPaperRole>;
  isAddingPaper: boolean;
  ingestingPaperId: string | null;
  focusedPaperId?: string | null;
  onAddLibraryPaperIdChange: (paperId: string) => void;
  onAddRoleChange: (role: ProjectPaperRole) => void;
  onAddPaper: (paperId: string, role: ProjectPaperRole) => void;
  onRemovePaper: (paperId: string) => void;
  onIngestPaperPdf: (paperId: string, pdfUrl: string | null) => void;
  onOpenDeepRead?: (paperId: string) => void;
  onOpenPeerReview?: (paperId: string) => void;
}

export function ResearchProjectPapersTab({
  projectId,
  projectPapers,
  availableToAdd,
  addLibraryPaperId,
  addRole,
  paperRoles,
  isAddingPaper,
  ingestingPaperId,
  focusedPaperId = null,
  onAddLibraryPaperIdChange,
  onAddRoleChange,
  onAddPaper,
  onRemovePaper,
  onIngestPaperPdf,
  onOpenDeepRead,
  onOpenPeerReview,
}: ResearchProjectPapersTabProps) {
  const { t } = useTranslation();

  return (
    <div className="space-y-4" data-testid="project-papers-tab">
      <Card>
        <CardContent className="flex flex-wrap items-center gap-2 pt-4 text-xs">
          <span className="font-medium text-muted-foreground">
            {t("research.workspace.addPaper")}:
          </span>
          <Select
            data-testid="project-add-paper-select"
            value={addLibraryPaperId}
            onChange={(e) => onAddLibraryPaperIdChange(e.target.value)}
            className="h-8 min-w-[220px] flex-1 text-xs"
          >
            <option value="">{t("research.workspace.selectLibraryPaper")}</option>
            {availableToAdd.map((p) => (
              <option key={p.id} value={p.id}>
                {p.title} {p.year ? `(${p.year})` : ""}
              </option>
            ))}
          </Select>
          <Select
            data-testid="project-add-role-select"
            value={addRole}
            onChange={(e) => onAddRoleChange(e.target.value as ProjectPaperRole)}
            className="h-8 w-32 text-xs"
          >
            {ROLES.map((r) => (
              <option key={r} value={r}>
                {t(`research.workspace.roles.${r}`)}
              </option>
            ))}
          </Select>
          <Button
            type="button"
            size="sm"
            data-testid="project-add-paper-btn"
            disabled={!addLibraryPaperId || isAddingPaper}
            onClick={() => onAddPaper(addLibraryPaperId, addRole)}
          >
            <Plus className="size-3.5" />
            {t("research.workspace.addAction")}
          </Button>
        </CardContent>
      </Card>

      {projectPapers.length === 0 ? (
        <EmptyState
          icon={BookOpen}
          title={t("research.workspace.noPapers")}
          description={t("research.workspace.noPapersDesc")}
        />
      ) : (
        <div className="space-y-2.5" data-testid="project-papers-list">
          {projectPapers.map((paper) => {
            const role = paperRoles[paper.id] ?? paper.projectRoles?.[projectId] ?? "related";
            const pdfBadgeState = getPaperPdfBadgeState(paper);
            const safePdfUrl = sanitizeHttpPaperUrl(paper.pdfUrl);
            const safeExternalUrl = sanitizeHttpPaperUrl(paper.url);
            const isFocused = focusedPaperId === paper.id;
            return (
              <Card
                key={paper.id}
                data-testid={`project-paper-${paper.id}`}
                data-focused={isFocused ? "true" : undefined}
                className={cn(isFocused && "border-primary ring-2 ring-primary/45")}
              >
                <CardContent className="flex flex-wrap items-center justify-between gap-3 pt-4 text-xs">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-semibold text-foreground">{paper.title}</span>
                      <Badge className="border-primary/40 bg-primary/10 text-[10px] text-primary">
                        {t(`research.workspace.roles.${role}`)}
                      </Badge>
                      {pdfBadgeState !== "metadata_only" ? (
                        <Badge className="border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                          {pdfBadgeState === "ready"
                            ? t("research.library.hasPdfBadge")
                            : t("research.library.parseStatusBadge", {
                                status: paper.materialParseStatus ?? "pending",
                              })}
                        </Badge>
                      ) : (
                        <Badge className="bg-muted text-[10px] text-muted-foreground">
                          {t("research.library.metadataOnlyBadge")}
                        </Badge>
                      )}
                    </div>
                    <div className="text-muted-foreground">{formatPaperByline(paper, 4)}</div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5">
                    <Select
                      aria-label={t("research.workspace.addRole")}
                      value={role}
                      onChange={(e) => onAddPaper(paper.id, e.target.value as ProjectPaperRole)}
                      className="h-7 w-28 text-xs"
                    >
                      {ROLES.map((r) => (
                        <option key={r} value={r}>
                          {t(`research.workspace.roles.${r}`)}
                        </option>
                      ))}
                    </Select>

                    {onOpenDeepRead && (
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid={`project-paper-deep-read-${paper.id}`}
                        onClick={() => onOpenDeepRead(paper.id)}
                      >
                        <BookOpen className="size-3.5" />
                        {t("researchFlow.handoffs.deepReadInProject")}
                      </Button>
                    )}

                    {onOpenPeerReview && (
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        data-testid={`project-paper-peer-review-${paper.id}`}
                        onClick={() => onOpenPeerReview(paper.id)}
                      >
                        <ShieldCheck className="size-3.5" />
                        {t("researchFlow.handoffs.peerReviewInProject")}
                      </Button>
                    )}

                    {paper.materialId ? (
                      <Link
                        to={`/reader/${paper.materialId}?projectId=${encodeURIComponent(projectId)}`}
                        className={buttonVariants({ size: "sm" })}
                      >
                        <BookOpen className="size-3.5" />
                        {t("research.search.openReader")}
                      </Link>
                    ) : safePdfUrl ? (
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={ingestingPaperId === paper.id}
                        onClick={() => onIngestPaperPdf(paper.id, safePdfUrl)}
                      >
                        {ingestingPaperId === paper.id ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <Download className="size-3.5" />
                        )}
                        {t("research.search.ingestPdf")}
                      </Button>
                    ) : null}

                    {safeExternalUrl && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("research.search.openExternal")}
                        onClick={() => void openExternalPaperUrl(safeExternalUrl)}
                      >
                        <ExternalLink className="size-3.5" />
                      </Button>
                    )}

                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      aria-label={t("research.workspace.removeFromProject")}
                      data-testid={`project-remove-paper-${paper.id}`}
                      onClick={() => onRemovePaper(paper.id)}
                    >
                      <Trash2 className="size-3.5 text-destructive" />
                    </Button>
                  </div>
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}
    </div>
  );
}
