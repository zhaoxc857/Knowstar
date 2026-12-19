import { useMemo } from "react";
import { BookOpen, Download, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { parsePaperTldrJson } from "@/features/reader/PaperNotesPanel";
import type {
  ArtifactDetail,
  ArtifactSummary,
  PaperView,
  RunSkillCommandArgs,
} from "@/lib/ipc";

interface ResearchProjectReadingTabProps {
  projectId: string;
  projectPapers: readonly PaperView[];
  readingPaper: PaperView | null;
  readingDetail: "brief" | "standard" | "deep";
  readingAddons: string[];
  readingArtifacts: readonly ArtifactSummary[];
  effectiveSelectedArtifactId: string | null;
  activeArtifactDetail: ArtifactDetail | undefined;
  startingSkill: string | null;
  onReadingPaperIdChange: (paperId: string) => void;
  onReadingDetailChange: (detail: "brief" | "standard" | "deep") => void;
  onReadingAddonsChange: (addons: string[]) => void;
  onSelectArtifact: (artifactId: string) => void;
  onRunSkill: (req: RunSkillCommandArgs) => void;
  onOpenExportModal: (artifact: ArtifactSummary) => void;
}

export function ResearchProjectReadingTab({
  projectId,
  projectPapers,
  readingPaper,
  readingDetail,
  readingAddons,
  readingArtifacts,
  effectiveSelectedArtifactId,
  activeArtifactDetail,
  startingSkill,
  onReadingPaperIdChange,
  onReadingDetailChange,
  onReadingAddonsChange,
  onSelectArtifact,
  onRunSkill,
  onOpenExportModal,
}: ResearchProjectReadingTabProps) {
  const { t, i18n } = useTranslation();

  const tldr = useMemo(
    () => parsePaperTldrJson(readingPaper?.tldrJson),
    [readingPaper?.tldrJson],
  );

  return (
    <div className="space-y-4" data-testid="project-reading-tab">
      {!readingPaper ? (
        <EmptyState
          icon={BookOpen}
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
                    {t("research.workspace.reading.selectPaper")}
                  </span>
                  <Select
                    data-testid="reading-paper-select"
                    value={readingPaper.id}
                    onChange={(e) => onReadingPaperIdChange(e.target.value)}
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
                    {t("research.workspace.reading.detailLabel")}
                  </span>
                  <Select
                    data-testid="reading-detail-select"
                    value={readingDetail}
                    onChange={(e) =>
                      onReadingDetailChange(e.target.value as "brief" | "standard" | "deep")
                    }
                  >
                    {(["brief", "standard", "deep"] as const).map((tier) => (
                      <option key={tier} value={tier}>
                        {t(`generate.detailTiers.${tier}`)}
                      </option>
                    ))}
                  </Select>
                </div>
              </div>

              <SkillAddonSelector
                stage="research"
                scopeKind="paper"
                selectedIds={readingAddons}
                onChange={onReadingAddonsChange}
                compact
              />

              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  size="sm"
                  data-testid="reading-run-quick-card"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.quick-card",
                      scopeKind: "paper",
                      scopeId: readingPaper.id,
                      paperId: readingPaper.id,
                      detail: readingDetail,
                      outLang: i18n.language,
                      addonSkillIds: readingAddons.length > 0 ? readingAddons : null,
                    })
                  }
                >
                  <Sparkles className="size-3.5" />
                  {t("research.workspace.reading.quickCardBtn")}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="reading-run-three-pass"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.three-pass",
                      scopeKind: "paper",
                      scopeId: readingPaper.id,
                      paperId: readingPaper.id,
                      detail: readingDetail,
                      outLang: i18n.language,
                      addonSkillIds: readingAddons.length > 0 ? readingAddons : null,
                    })
                  }
                >
                  {t("research.workspace.reading.threePassBtn")}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="reading-run-bilingual"
                  disabled={Boolean(startingSkill)}
                  onClick={() =>
                    onRunSkill({
                      skillId: "ks.research.bilingual-digest",
                      scopeKind: "paper",
                      scopeId: readingPaper.id,
                      paperId: readingPaper.id,
                      detail: readingDetail,
                      outLang: i18n.language,
                      addonSkillIds: readingAddons.length > 0 ? readingAddons : null,
                    })
                  }
                >
                  {t("research.workspace.reading.bilingualBtn")}
                </Button>
              </div>
            </CardContent>
          </Card>

          {/* TL;DR Structured Card */}
          <Card data-testid="reading-tldr-card">
            <CardHeader className="pb-2">
              <CardTitle className="text-base">
                {t("research.workspace.reading.tldrTitle")}
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-2 text-xs">
              {!tldr ? (
                <p className="text-muted-foreground">
                  {t("research.workspace.reading.tldrEmpty")}
                </p>
              ) : (
                <div className="grid gap-3 md:grid-cols-2">
                  {tldr.researchQuestion && (
                    <div>
                      <div className="font-semibold">
                        {t("research.workspace.reading.tldrFields.researchQuestion")}
                      </div>
                      <p className="mt-0.5 text-muted-foreground">{tldr.researchQuestion}</p>
                    </div>
                  )}
                  {tldr.coreHypothesis && (
                    <div>
                      <div className="font-semibold">
                        {t("research.workspace.reading.tldrFields.coreHypothesis")}
                      </div>
                      <p className="mt-0.5 text-muted-foreground">{tldr.coreHypothesis}</p>
                    </div>
                  )}
                  {tldr.methodology && (
                    <div className="md:col-span-2">
                      <div className="font-semibold">
                        {t("research.workspace.reading.tldrFields.methodology")}
                      </div>
                      <p className="mt-0.5 text-muted-foreground">{tldr.methodology}</p>
                    </div>
                  )}
                  {(
                    [
                      "datasetsAndBaselines",
                      "keyFindings",
                      "novelty",
                      "limitations",
                      "codeAndDataLinks",
                    ] as const
                  ).map((fieldKey) => {
                    const list = tldr[fieldKey];
                    if (!list || list.length === 0) return null;
                    return (
                      <div key={fieldKey}>
                        <div className="font-semibold">
                          {t(`research.workspace.reading.tldrFields.${fieldKey}`)}
                        </div>
                        <ul className="mt-0.5 list-disc space-y-0.5 pl-4 text-muted-foreground">
                          {list.map((item, idx) => (
                            <li key={idx}>{item}</li>
                          ))}
                        </ul>
                      </div>
                    );
                  })}
                </div>
              )}
            </CardContent>
          </Card>

          {/* Paper Artifacts */}
          <div className="space-y-2">
            <h3 className="text-sm font-semibold">
              {t("research.workspace.reading.artifactsTitle", {
                count: readingArtifacts.length,
              })}
            </h3>
            {readingArtifacts.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                {t("research.workspace.reading.noArtifacts")}
              </p>
            ) : (
              <div className="flex flex-wrap gap-2">
                {readingArtifacts.map((art) => (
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
            )}
          </div>

          {activeArtifactDetail &&
            readingArtifacts.some((a) => a.id === activeArtifactDetail.summary.id) && (
              <Card data-testid="reading-artifact-viewer">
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
                      paperId: readingPaper.id,
                      researchProjectId: projectId,
                      materialId:
                        activeArtifactDetail.summary.materialId ?? readingPaper.materialId,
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
