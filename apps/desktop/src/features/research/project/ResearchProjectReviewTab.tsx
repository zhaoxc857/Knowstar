import { Download, Lightbulb, MessageSquare, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { ReproChecklistPanel } from "@/features/research/ReproChecklistPanel";
import type {
  ArtifactDetail,
  ArtifactSummary,
  PaperView,
  RunSkillCommandArgs,
} from "@/lib/ipc";
import { parseArtifactPaperId } from "./types";

interface ResearchProjectReviewTabProps {
  projectId: string;
  projectPapers: readonly PaperView[];
  reviewPaper: PaperView | null;
  ideaScope: "research_project" | "paper";
  reviewAddons: string[];
  reviewArtifacts: readonly ArtifactSummary[];
  effectiveSelectedArtifactId: string | null;
  activeArtifactDetail: ArtifactDetail | undefined;
  startingSkill: string | null;
  onReviewPaperIdChange: (paperId: string) => void;
  onIdeaScopeChange: (scope: "research_project" | "paper") => void;
  onReviewAddonsChange: (addons: string[]) => void;
  onSelectArtifact: (artifactId: string) => void;
  onRunSkill: (req: RunSkillCommandArgs) => void;
  onOpenExportModal: (artifact: ArtifactSummary) => void;
  onSimulateRebuttal: (artifact: ArtifactDetail, reviewPaper: PaperView) => void;
}

export function ResearchProjectReviewTab({
  projectId,
  projectPapers,
  reviewPaper,
  ideaScope,
  reviewAddons,
  reviewArtifacts,
  effectiveSelectedArtifactId,
  activeArtifactDetail,
  startingSkill,
  onReviewPaperIdChange,
  onIdeaScopeChange,
  onReviewAddonsChange,
  onSelectArtifact,
  onRunSkill,
  onOpenExportModal,
  onSimulateRebuttal,
}: ResearchProjectReviewTabProps) {
  const { t, i18n } = useTranslation();

  return (
    <div className="space-y-4" data-testid="project-review-tab">
      {!reviewPaper ? (
        <EmptyState
          icon={ShieldCheck}
          title={t("research.workspace.noPapers")}
          description={t("research.workspace.reading.noSelection")}
        />
      ) : (
        <>
          <Card>
            <CardContent className="space-y-3 pt-4 text-xs">
              <div className="grid gap-3 md:grid-cols-2">
                <div className="space-y-1">
                  <span className="font-medium text-muted-foreground">
                    {t("research.workspace.review.selectPaper")}
                  </span>
                  <Select
                    data-testid="review-paper-select"
                    value={reviewPaper.id}
                    onChange={(e) => onReviewPaperIdChange(e.target.value)}
                  >
                    {projectPapers.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.title}
                      </option>
                    ))}
                  </Select>
                </div>
                <div className="space-y-1">
                  <span className="font-medium text-muted-foreground">
                    {t("research.workspace.review.ideaScopeLabel")}
                  </span>
                  <Select
                    data-testid="review-idea-scope-select"
                    value={ideaScope}
                    onChange={(e) =>
                      onIdeaScopeChange(e.target.value as "research_project" | "paper")
                    }
                  >
                    <option value="research_project">
                      {t("research.workspace.review.ideaScopeProject", {
                        count: projectPapers.length,
                      })}
                    </option>
                    <option value="paper">{t("research.workspace.review.ideaScopePaper")}</option>
                  </Select>
                </div>
              </div>

              <SkillAddonSelector
                stage="research"
                scopeKind={ideaScope}
                selectedIds={reviewAddons}
                onChange={onReviewAddonsChange}
                compact
              />

              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  size="sm"
                  data-testid="review-run-peer-review-btn"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.peer-review",
                      scopeKind: "paper",
                      scopeId: reviewPaper.id,
                      paperId: reviewPaper.id,
                      outLang: i18n.language,
                      addonSkillIds: reviewAddons.length > 0 ? reviewAddons : null,
                    })
                  }
                >
                  <ShieldCheck className="size-3.5" />
                  {t("research.workspace.review.peerReviewBtn")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid="review-run-repro-btn"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.repro-checklist",
                      scopeKind: "paper",
                      scopeId: reviewPaper.id,
                      paperId: reviewPaper.id,
                      outLang: i18n.language,
                    })
                  }
                >
                  {t("research.workspace.review.reproBtn")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid="review-run-idea-spark-btn"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.idea-spark",
                      scopeKind: ideaScope,
                      scopeId: ideaScope === "research_project" ? projectId : reviewPaper.id,
                      paperId: ideaScope === "paper" ? reviewPaper.id : null,
                      paperIds:
                        ideaScope === "research_project" ? projectPapers.map((p) => p.id) : null,
                      outLang: i18n.language,
                      addonSkillIds: reviewAddons.length > 0 ? reviewAddons : null,
                    })
                  }
                >
                  <Lightbulb className="size-3.5" />
                  {t("research.workspace.review.ideaSparkBtn")}
                </Button>
              </div>
            </CardContent>
          </Card>

          <ReproChecklistPanel
            paper={reviewPaper}
            auditing={startingSkill === "ks.research.repro-checklist"}
            onRunAudit={() =>
              onRunSkill({
                skillId: "ks.research.repro-checklist",
                scopeKind: "paper",
                scopeId: reviewPaper.id,
                paperId: reviewPaper.id,
                outLang: i18n.language,
              })
            }
          />

          {/* Peer Review & Idea Spark Artifacts */}
          <div className="flex flex-wrap gap-2">
            {reviewArtifacts.map((art) => (
              <Button
                key={art.id}
                type="button"
                size="sm"
                variant={effectiveSelectedArtifactId === art.id ? "default" : "outline"}
                onClick={() => onSelectArtifact(art.id)}
              >
                {art.title}
              </Button>
            ))}
          </div>

          {activeArtifactDetail &&
            reviewArtifacts.some((a) => a.id === activeArtifactDetail.summary.id) && (
              <Card data-testid="review-artifact-viewer">
                <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-2">
                  <CardTitle className="text-base">{activeArtifactDetail.summary.title}</CardTitle>
                  <div className="flex items-center gap-2">
                    {activeArtifactDetail.summary.skillId === "ks.research.peer-review" && (
                      <Button
                        type="button"
                        size="sm"
                        data-testid="simulate-rebuttal-btn"
                        onClick={() => onSimulateRebuttal(activeArtifactDetail, reviewPaper)}
                      >
                        <MessageSquare className="size-3.5" />
                        {t("research.workspace.review.simulateRebuttal")}
                      </Button>
                    )}
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      onClick={() => onOpenExportModal(activeArtifactDetail.summary)}
                    >
                      <Download className="size-3.5" />
                      {t("export.action")}
                    </Button>
                  </div>
                </CardHeader>
                <CardContent>
                  <DocRenderer
                    content={activeArtifactDetail.contentMd}
                    citations={activeArtifactDetail.citations}
                    autoResolveCitations
                    enableSelectionMenu
                    selectionContext={{
                      paperId: parseArtifactPaperId(activeArtifactDetail.metadataJson),
                      researchProjectId: projectId,
                      materialId: activeArtifactDetail.summary.materialId,
                      artifactId: activeArtifactDetail.summary.id,
                      label: activeArtifactDetail.summary.title,
                    }}
                  />
                </CardContent>
              </Card>
            )}
        </>
      )}
    </div>
  );
}
