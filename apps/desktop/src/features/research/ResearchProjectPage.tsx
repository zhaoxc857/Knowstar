import { ArrowLeft, Brain, FileUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router";
import { AgentMemoryModal } from "@/components/AgentMemoryModal";
import { ExportModal } from "@/components/ExportModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { CitationGraphView } from "@/features/research/CitationGraphView";
import { PaperImportModal } from "@/features/research/PaperImportModal";
import { WorkbenchDatasetPanel } from "@/features/research/WorkbenchDatasetPanel";
import { WorkbenchExperimentPanel } from "@/features/research/WorkbenchExperimentPanel";
import { WorkbenchManuscriptPanel } from "@/features/research/WorkbenchManuscriptPanel";
import { WorkbenchResultsPanel } from "@/features/research/WorkbenchResultsPanel";
import { WorkbenchScoutPanel } from "@/features/research/WorkbenchScoutPanel";
import { ResearchProjectPapersTab } from "@/features/research/project/ResearchProjectPapersTab";
import { ResearchProjectReadingTab } from "@/features/research/project/ResearchProjectReadingTab";
import { ResearchProjectReviewTab } from "@/features/research/project/ResearchProjectReviewTab";
import { ResearchProjectSynthesisTab } from "@/features/research/project/ResearchProjectSynthesisTab";
import { ResearchStageStepper } from "@/features/research/project/ResearchStageStepper";
import { useResearchProjectWorkspace } from "@/features/research/project/useResearchProjectWorkspace";

export function ResearchProjectPage() {
  const { projectId } = useParams<{ projectId: string }>();
  return <ResearchProjectPageBody key={projectId ?? ""} projectId={projectId} />;
}

function ResearchProjectPageBody({ projectId }: { projectId: string | undefined }) {
  const { t } = useTranslation();
  const ws = useResearchProjectWorkspace(projectId);

  if (ws.isLoading) {
    return (
      <div className="py-12 text-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (!ws.project) {
    return (
      <div className="space-y-4">
        <Link to="/research?tab=projects" className={buttonVariants({ variant: "ghost", size: "sm" })}>
          <ArrowLeft className="size-4" />
          {t("research.projects.backToHub")}
        </Link>
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {t("research.projects.notFound")}
        </div>
      </div>
    );
  }

  const project = ws.project;

  return (
    <div className="space-y-5" data-testid="research-project-page">
      {/* Header */}
      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Link
            to="/research?tab=projects"
            className={buttonVariants({ variant: "ghost", size: "sm" })}
          >
            <ArrowLeft className="size-4" />
            {t("research.projects.backToHub")}
          </Link>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="project-memories-trigger"
              onClick={() => ws.setMemoryModalOpen(true)}
            >
              <Brain className="size-4 text-primary" />
              {t("agentMemory.triggerBtn")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="project-import-papers-btn"
              onClick={() => ws.setImportModalOpen(true)}
            >
              <FileUp className="size-4" />
              {t("research.library.importBtn")}
            </Button>
          </div>
        </div>

        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0 space-y-1">
            <h1 className="text-2xl font-semibold tracking-tight">{project.title}</h1>
            {project.field && <p className="text-sm text-muted-foreground">{project.field}</p>}
            {project.description && (
              <p className="max-w-3xl text-xs leading-5 text-muted-foreground">
                {project.description}
              </p>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Badge className="ks-glass-surface">
              {t("research.projects.statsPapers", { count: ws.projectPapers.length })}
            </Badge>
            <Badge className="border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300">
              {t("research.projects.statsFinished", { count: project.finishedCount })}
            </Badge>
            <Badge className="border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300">
              {t("research.projects.statsPdfs", { count: ws.pdfReadyCount })}
            </Badge>
          </div>
        </div>
      </div>

      {/* 5-Stage Guided Stepper + Epistemic Switcher + Collapsible Sub-Views */}
      <ResearchStageStepper
        stages={ws.stagesMeta}
        activeStage={ws.activeStage}
        activeTab={ws.activeTab}
        epistemicMode={ws.epistemicMode}
        epistemicInspectorOpen={ws.epistemicInspectorOpen}
        epistemicQuickText={ws.epistemicQuickText}
        lastEpistemicReport={ws.lastEpistemicReport}
        isValidatingEpistemic={ws.isValidatingEpistemic}
        liveCounts={ws.stepperLiveCounts}
        onSelectStage={ws.handleSelectStage}
        onSelectTab={ws.setActiveTab}
        onSwitchEpistemicMode={(mode) => void ws.handleSwitchEpistemicMode(mode)}
        onToggleEpistemicInspector={() => ws.setEpistemicInspectorOpen((v) => !v)}
        onCloseEpistemicInspector={() => ws.setEpistemicInspectorOpen(false)}
        onEpistemicQuickTextChange={ws.setEpistemicQuickText}
        onValidateEpistemic={ws.validateEpistemic}
        onLaunchStageAgent={ws.handleStageQuickAgentLaunch}
      />

      {ws.actionError && (
        <div
          role="alert"
          data-testid="project-action-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {ws.actionError}
        </div>
      )}

      {ws.activeTab === "papers" && (
        <ResearchProjectPapersTab
          projectId={project.id}
          projectPapers={ws.projectPapers}
          availableToAdd={ws.availableToAdd}
          addLibraryPaperId={ws.addLibraryPaperId}
          addRole={ws.addRole}
          paperRoles={ws.paperRoles}
          isAddingPaper={ws.isAddingPaper}
          ingestingPaperId={ws.ingestingPaperId}
          focusedPaperId={ws.focusedPaperId}
          onAddLibraryPaperIdChange={ws.setAddLibraryPaperId}
          onAddRoleChange={ws.setAddRole}
          onAddPaper={ws.handleAddPaper}
          onRemovePaper={ws.handleRemovePaper}
          onIngestPaperPdf={(paperId, pdfUrl) => void ws.handleIngestPaperPdf(paperId, pdfUrl)}
          onOpenDeepRead={(paperId) =>
            ws.navigateToProjectTarget({ tab: "reading", paperId })
          }
          onOpenPeerReview={(paperId) =>
            ws.navigateToProjectTarget({ tab: "review", paperId })
          }
        />
      )}

      {ws.activeTab === "reading" && (
        <ResearchProjectReadingTab
          projectId={project.id}
          projectPapers={ws.projectPapers}
          readingPaper={ws.readingPaper}
          readingDetail={ws.readingDetail}
          readingAddons={ws.readingAddons}
          readingArtifacts={ws.readingArtifacts}
          effectiveSelectedArtifactId={ws.effectiveSelectedArtifactId}
          activeArtifactDetail={ws.activeArtifactDetail}
          startingSkill={ws.startingSkill}
          onReadingPaperIdChange={ws.setReadingPaperId}
          onReadingDetailChange={ws.setReadingDetail}
          onReadingAddonsChange={ws.setReadingAddons}
          onSelectArtifact={(id) => ws.selectArtifactForTab("reading", id)}
          onRunSkill={(req) => void ws.runResearchSkill(req)}
          onOpenExportModal={(art) => ws.handleOpenExportModal(art)}
          onOpenPeerReview={(paperId) =>
            ws.navigateToProjectTarget({ tab: "review", paperId })
          }
          onOpenPapersPool={(paperId) =>
            ws.navigateToProjectTarget({ tab: "papers", paperId })
          }
        />
      )}

      {ws.activeTab === "synthesis" && (
        <ResearchProjectSynthesisTab
          projectId={project.id}
          projectPapers={ws.projectPapers}
          synthesisPaperIds={ws.synthesisPaperIds}
          bibStyle={ws.bibStyle}
          bibPreviewContent={ws.bibPreviewContent}
          synthesisAddons={ws.synthesisAddons}
          synthesisArtifacts={ws.synthesisArtifacts}
          effectiveSelectedArtifactId={ws.effectiveSelectedArtifactId}
          activeArtifactDetail={ws.activeArtifactDetail}
          charterTargetVenue={ws.charterTargetVenue}
          startingSkill={ws.startingSkill}
          onSelectAllPapers={ws.selectAllSynthesisPapers}
          onClearSelectedPapers={ws.clearSynthesisPapers}
          onTogglePaper={ws.toggleSynthesisPaper}
          onBibStyleChange={ws.setBibStyle}
          onSynthesisAddonsChange={ws.setSynthesisAddons}
          onSelectArtifact={(id) => ws.selectArtifactForTab("synthesis", id)}
          onRunSkill={(req) => void ws.runResearchSkill(req)}
          onOpenExportModal={(art) => ws.handleOpenExportModal(art)}
          onOpenDeepRead={(paperId) =>
            ws.navigateToProjectTarget({ tab: "reading", paperId })
          }
        />
      )}

      {ws.activeTab === "review" && (
        <ResearchProjectReviewTab
          projectId={project.id}
          projectPapers={ws.projectPapers}
          reviewPaper={ws.reviewPaper}
          ideaScope={ws.ideaScope}
          reviewAddons={ws.reviewAddons}
          reviewArtifacts={ws.reviewArtifacts}
          effectiveSelectedArtifactId={ws.effectiveSelectedArtifactId}
          activeArtifactDetail={ws.activeArtifactDetail}
          startingSkill={ws.startingSkill}
          onReviewPaperIdChange={ws.setReviewPaperId}
          onIdeaScopeChange={ws.setIdeaScope}
          onReviewAddonsChange={ws.setReviewAddons}
          onSelectArtifact={(id) => ws.selectArtifactForTab("review", id)}
          onRunSkill={(req) => void ws.runResearchSkill(req)}
          onOpenExportModal={(art) => ws.handleOpenExportModal(art)}
          onSimulateRebuttal={ws.handleSimulateRebuttal}
        />
      )}

      {ws.activeTab === "graph" && (
        <div data-testid="project-graph-tab">
          <CitationGraphView projectId={project.id} papers={ws.projectPapers} />
        </div>
      )}

      {ws.activeTab === "scout" && (
        <div data-testid="project-scout-tab">
          <WorkbenchScoutPanel
            projectId={project.id}
            projectPapers={ws.projectPapers}
            epistemicMode={ws.epistemicMode}
            onEpistemicReport={ws.setLastEpistemicReport}
            autoRunScoutToken={ws.autoRunScoutToken}
            onConsumeAutoRunScout={ws.consumeAutoRunScout}
            autoRunAdvisorToken={ws.autoRunAdvisorToken}
            onConsumeAutoRunAdvisor={ws.consumeAutoRunAdvisor}
          />
        </div>
      )}

      {ws.activeTab === "datasets" && (
        <div data-testid="project-datasets-tab">
          <WorkbenchDatasetPanel
            projectId={project.id}
            epistemicMode={ws.epistemicMode}
            onEpistemicReport={ws.setLastEpistemicReport}
            autoRunToken={ws.autoRunDatasetToken}
            onConsumeAutoRun={ws.consumeAutoRunDataset}
          />
        </div>
      )}

      {ws.activeTab === "results" && (
        <div data-testid="project-results-tab">
          <WorkbenchResultsPanel projectId={project.id} />
        </div>
      )}

      {ws.activeTab === "experiments" && (
        <div data-testid="project-experiments-tab">
          <WorkbenchExperimentPanel
            projectId={project.id}
            epistemicMode={ws.epistemicMode}
            onEpistemicReport={ws.setLastEpistemicReport}
            autoRunToken={ws.autoRunExperimentToken}
            onConsumeAutoRun={ws.consumeAutoRunExperiment}
          />
        </div>
      )}

      {ws.activeTab === "manuscript" && (
        <div data-testid="project-manuscript-tab">
          <WorkbenchManuscriptPanel
            projectId={project.id}
            epistemicMode={ws.epistemicMode}
            onEpistemicReport={ws.setLastEpistemicReport}
            autoRunAuditorToken={ws.autoRunAuditorToken}
            onConsumeAutoRunAuditor={ws.consumeAutoRunAuditor}
            onExportCompiledArtifact={(artifact, venue) => ws.handleOpenExportModal(artifact, venue)}
          />
        </div>
      )}

      <AgentMemoryModal
        isOpen={ws.memoryModalOpen}
        onClose={() => ws.setMemoryModalOpen(false)}
        defaultScopeKind="research_project"
        defaultScopeId={project.id}
        scopeTitle={project.title}
      />

      <PaperImportModal
        isOpen={ws.importModalOpen}
        onClose={() => ws.setImportModalOpen(false)}
        defaultProjectId={project.id}
      />

      <ExportModal
        isOpen={Boolean(ws.exportModalArtifact)}
        onClose={() => ws.setExportModalArtifact(null)}
        artifacts={ws.exportModalArtifact ? [ws.exportModalArtifact] : []}
        projectId={project.id}
        defaultVenue={ws.exportModalVenue}
        availableFormats={["markdown", "markdown_zip", "docx", "pdf", "html", "latex_zip"]}
      />
    </div>
  );
}
