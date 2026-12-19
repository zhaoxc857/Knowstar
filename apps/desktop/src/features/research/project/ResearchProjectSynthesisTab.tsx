import { BookOpen, ChevronDown, Download, GitCompare, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select, Textarea } from "@/components/ui/form";
import { CompareMatrixView } from "@/features/research/CompareMatrixView";
import type {
  AcademicVenue,
  ArtifactDetail,
  ArtifactSummary,
  CitationExportFormat,
  PaperView,
  RunSkillCommandArgs,
} from "@/lib/ipc";
import { formatPaperByline } from "@/lib/researchFormatters";
import { MAX_COMPARE_MATRIX_PAPERS } from "./types";

interface ResearchProjectSynthesisTabProps {
  projectId: string;
  projectPapers: readonly PaperView[];
  synthesisPaperIds: string[];
  bibStyle: CitationExportFormat;
  bibPreviewContent: string | undefined;
  synthesisAddons: string[];
  synthesisArtifacts: readonly ArtifactSummary[];
  effectiveSelectedArtifactId: string | null;
  activeArtifactDetail: ArtifactDetail | undefined;
  charterTargetVenue: AcademicVenue;
  startingSkill: string | null;
  onSelectAllPapers: () => void;
  onClearSelectedPapers: () => void;
  onTogglePaper: (paperId: string) => void;
  onBibStyleChange: (style: CitationExportFormat) => void;
  onSynthesisAddonsChange: (addons: string[]) => void;
  onSelectArtifact: (artifactId: string) => void;
  onRunSkill: (req: RunSkillCommandArgs) => void;
  onOpenExportModal: (artifact: ArtifactSummary) => void;
  onOpenDeepRead?: (paperId: string) => void;
}

export function ResearchProjectSynthesisTab({
  projectId,
  projectPapers,
  synthesisPaperIds,
  bibStyle,
  bibPreviewContent,
  synthesisAddons,
  synthesisArtifacts,
  effectiveSelectedArtifactId,
  activeArtifactDetail,
  charterTargetVenue,
  startingSkill,
  onSelectAllPapers,
  onClearSelectedPapers,
  onTogglePaper,
  onBibStyleChange,
  onSynthesisAddonsChange,
  onSelectArtifact,
  onRunSkill,
  onOpenExportModal,
  onOpenDeepRead,
}: ResearchProjectSynthesisTabProps) {
  const { t, i18n } = useTranslation();

  return (
    <div className="space-y-4" data-testid="project-synthesis-tab">
      <Card>
        <CardContent className="space-y-3 pt-4 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="font-semibold">
              {t("research.workspace.synthesis.selectPapersTitle", {
                count: synthesisPaperIds.length,
              })}
            </span>
            <div className="flex gap-2">
              <Button type="button" size="sm" variant="ghost" onClick={onSelectAllPapers}>
                {t("research.workspace.synthesis.selectAll")}
              </Button>
              <Button type="button" size="sm" variant="ghost" onClick={onClearSelectedPapers}>
                {t("research.workspace.synthesis.clearSelection")}
              </Button>
            </div>
          </div>

          <div className="grid gap-1.5 sm:grid-cols-2">
            {projectPapers.map((p) => {
              const byline = formatPaperByline(p, 2);
              return (
                <div
                  key={p.id}
                  className="flex items-center justify-between gap-2 rounded-md border border-border px-2.5 py-1.5 hover:bg-accent/40"
                >
                  <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                    <input
                      type="checkbox"
                      data-testid={`synthesis-select-${p.id}`}
                      checked={synthesisPaperIds.includes(p.id)}
                      onChange={() => onTogglePaper(p.id)}
                      className="size-4 shrink-0 accent-primary"
                    />
                    <div className="min-w-0">
                      <div className="truncate font-medium text-foreground">{p.title}</div>
                      {byline && (
                        <div className="truncate text-[11px] text-muted-foreground">{byline}</div>
                      )}
                    </div>
                  </label>
                  {onOpenDeepRead && (
                    <button
                      type="button"
                      data-testid={`synthesis-deep-read-${p.id}`}
                      title={t("researchFlow.handoffs.deepReadInProject")}
                      onClick={() => onOpenDeepRead(p.id)}
                      className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                    >
                      <BookOpen className="size-3" />
                      <span>{t("researchFlow.handoffs.deepReadInProject")}</span>
                    </button>
                  )}
                </div>
              );
            })}
          </div>

          <SkillAddonSelector
            stage="research"
            scopeKind="research_project"
            selectedIds={synthesisAddons}
            onChange={onSynthesisAddonsChange}
            compact
          />

          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                data-testid="synthesis-run-compare-btn"
                disabled={
                  Boolean(startingSkill) ||
                  synthesisPaperIds.length < 2 ||
                  synthesisPaperIds.length > MAX_COMPARE_MATRIX_PAPERS
                }
                onClick={() =>
                  onRunSkill({
                    skillId: "ks.research.compare-matrix",
                    scopeKind: "research_project",
                    scopeId: projectId,
                    paperIds: synthesisPaperIds,
                    outLang: i18n.language,
                    addonSkillIds: synthesisAddons.length > 0 ? synthesisAddons : null,
                  })
                }
              >
                <GitCompare className="size-3.5" />
                {t("research.workspace.synthesis.runCompare")}
              </Button>
              <span className="text-muted-foreground">
                {t("research.workspace.synthesis.compareHint")}
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <Select
                aria-label={t("research.workspace.synthesis.citationStyleLabel")}
                data-testid="synthesis-bib-style-select"
                value={bibStyle}
                onChange={(e) => onBibStyleChange(e.target.value as CitationExportFormat)}
                className="h-8 w-36 text-xs"
              >
                <option value="gbt7714">GB/T 7714-2015</option>
                <option value="apa">APA 7th</option>
                <option value="bibtex">BibTeX</option>
              </Select>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="synthesis-run-review-btn"
                disabled={Boolean(startingSkill) || synthesisPaperIds.length === 0}
                onClick={() =>
                  onRunSkill({
                    skillId: "ks.research.literature-review",
                    scopeKind: "research_project",
                    scopeId: projectId,
                    paperIds: synthesisPaperIds,
                    citationStyle: bibStyle,
                    outLang: i18n.language,
                    addonSkillIds: synthesisAddons.length > 0 ? synthesisAddons : null,
                  })
                }
              >
                <Sparkles className="size-3.5" />
                {t("research.workspace.synthesis.runReview")}
              </Button>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* Dynamic Bibliography Preview (Progressive Disclosure) */}
      {bibPreviewContent && (
        <Card>
          <CardContent className="pt-4">
            <details className="text-xs">
              <summary
                data-testid="synthesis-bib-advanced-toggle"
                className="flex cursor-pointer list-none items-center justify-between font-semibold text-foreground"
              >
                <span>{t("research.workspace.synthesis.switchBibPreview")}</span>
                <ChevronDown className="size-4 text-muted-foreground" />
              </summary>
              <Textarea
                readOnly
                rows={5}
                data-testid="synthesis-bib-preview"
                value={bibPreviewContent}
                className="mt-2.5 font-mono text-xs"
              />
            </details>
          </CardContent>
        </Card>
      )}

      {/* Synthesis Artifacts */}
      <div className="flex flex-wrap gap-2">
        {synthesisArtifacts.map((art) => (
          <Button
            key={art.id}
            type="button"
            size="sm"
            data-testid={`synthesis-artifact-btn-${art.id}`}
            variant={effectiveSelectedArtifactId === art.id ? "default" : "outline"}
            onClick={() => onSelectArtifact(art.id)}
          >
            {art.title}
          </Button>
        ))}
      </div>

      {activeArtifactDetail &&
        synthesisArtifacts.some((a) => a.id === activeArtifactDetail.summary.id) &&
        (activeArtifactDetail.summary.skillId === "ks.research.compare-matrix" ? (
          <CompareMatrixView
            key={activeArtifactDetail.summary.id}
            artifact={activeArtifactDetail.summary}
            contentMd={activeArtifactDetail.contentMd}
            citations={activeArtifactDetail.citations}
            projectId={projectId}
            targetVenue={charterTargetVenue}
          />
        ) : (
          <Card data-testid="synthesis-review-viewer">
            <CardHeader className="flex flex-row items-center justify-between gap-2 pb-2">
              <CardTitle className="text-base">{activeArtifactDetail.summary.title}</CardTitle>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => onOpenExportModal(activeArtifactDetail.summary)}
              >
                <Download className="size-3.5" />
                {t("export.action")}
              </Button>
            </CardHeader>
            <CardContent>
              <DocRenderer
                content={activeArtifactDetail.contentMd}
                citations={activeArtifactDetail.citations}
                autoResolveCitations
                enableSelectionMenu
                selectionContext={{
                  researchProjectId: projectId,
                  materialId: activeArtifactDetail.summary.materialId,
                  artifactId: activeArtifactDetail.summary.id,
                  label: activeArtifactDetail.summary.title,
                }}
              />
            </CardContent>
          </Card>
        ))}
    </div>
  );
}
