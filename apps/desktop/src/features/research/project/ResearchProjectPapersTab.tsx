import { BookOpen, Download, ExternalLink, Loader2, Plus, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { EmptyState } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { isSafePaperUrl, openExternalPaperUrl } from "@/lib/external";
import type { PaperView, ProjectPaperRole } from "@/lib/ipc";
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
  onAddLibraryPaperIdChange: (paperId: string) => void;
  onAddRoleChange: (role: ProjectPaperRole) => void;
  onAddPaper: (paperId: string, role: ProjectPaperRole) => void;
  onRemovePaper: (paperId: string) => void;
  onIngestPaperPdf: (paperId: string, pdfUrl: string | null) => void;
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
  onAddLibraryPaperIdChange,
  onAddRoleChange,
  onAddPaper,
  onRemovePaper,
  onIngestPaperPdf,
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
            return (
              <Card key={paper.id} data-testid={`project-paper-${paper.id}`}>
                <CardContent className="flex flex-wrap items-center justify-between gap-3 pt-4 text-xs">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-semibold text-foreground">{paper.title}</span>
                      <Badge className="border-primary/40 bg-primary/10 text-[10px] text-primary">
                        {t(`research.workspace.roles.${role}`)}
                      </Badge>
                      {paper.materialId ? (
                        <Badge className="border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                          {t("research.library.hasPdfBadge")}
                        </Badge>
                      ) : (
                        <Badge className="bg-muted text-[10px] text-muted-foreground">
                          {t("research.library.metadataOnlyBadge")}
                        </Badge>
                      )}
                    </div>
                    <div className="text-muted-foreground">
                      {[
                        paper.authors.slice(0, 4).join(", "),
                        paper.venue,
                        paper.year ? String(paper.year) : null,
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </div>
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

                    {paper.materialId ? (
                      <Link
                        to={`/reader/${paper.materialId}`}
                        className={buttonVariants({ size: "sm" })}
                      >
                        <BookOpen className="size-3.5" />
                        {t("research.search.openReader")}
                      </Link>
                    ) : paper.pdfUrl ? (
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={ingestingPaperId === paper.id}
                        onClick={() => onIngestPaperPdf(paper.id, paper.pdfUrl)}
                      >
                        {ingestingPaperId === paper.id ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <Download className="size-3.5" />
                        )}
                        {t("research.search.ingestPdf")}
                      </Button>
                    ) : null}

                    {isSafePaperUrl(paper.url) && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("research.search.openExternal")}
                        onClick={() => void openExternalPaperUrl(paper.url!)}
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
