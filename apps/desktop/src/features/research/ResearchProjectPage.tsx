import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowLeft,
  BookOpen,
  Brain,
  CheckCircle2,
  ChevronDown,
  Compass,
  Database,
  Download,
  ExternalLink,
  FileUp,
  FlaskConical,
  GitCompare,
  Lightbulb,
  Loader2,
  MessageSquare,
  Plus,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useParams, useSearchParams } from "react-router";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { EmptyState } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Select, Textarea } from "@/components/ui/form";
import { parsePaperTldrJson } from "@/features/reader/PaperNotesPanel";
import { CitationGraphView } from "@/features/research/CitationGraphView";
import { CompareMatrixView } from "@/features/research/CompareMatrixView";
import { PaperImportModal } from "@/features/research/PaperImportModal";
import { ReproChecklistPanel } from "@/features/research/ReproChecklistPanel";
import { WorkbenchDatasetPanel } from "@/features/research/WorkbenchDatasetPanel";
import { WorkbenchExperimentPanel } from "@/features/research/WorkbenchExperimentPanel";
import { WorkbenchManuscriptPanel } from "@/features/research/WorkbenchManuscriptPanel";
import { WorkbenchResultsPanel } from "@/features/research/WorkbenchResultsPanel";
import { WorkbenchScoutPanel } from "@/features/research/WorkbenchScoutPanel";
import { AgentMemoryModal } from "@/features/tutor/AgentMemoryModal";
import { useErrorText } from "@/lib/errors";
import { isSafePaperUrl, openExternalPaperUrl } from "@/lib/external";
import {
  api,
  type AcademicVenue,
  type ArtifactSummary,
  type CitationExportFormat,
  type ProjectPaperRole,
  type RunSkillCommandArgs,
} from "@/lib/ipc";
import {
  normalizeAcademicVenue,
  researchWorkbenchApi,
  type EpistemicMode,
  type EpistemicValidationReport,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

type ProjectTab =
  | "papers"
  | "reading"
  | "synthesis"
  | "review"
  | "graph"
  | "scout"
  | "datasets"
  | "results"
  | "experiments"
  | "manuscript";

type ResearchStageId = 1 | 2 | 3 | 4 | 5;

const STAGE_PRIMARY_TAB: Record<ResearchStageId, ProjectTab> = {
  1: "papers",
  2: "scout",
  3: "datasets",
  4: "experiments",
  5: "manuscript",
};

const STAGE_TABS: Record<ResearchStageId, readonly ProjectTab[]> = {
  1: ["papers", "reading", "synthesis", "graph"],
  2: ["scout", "review"],
  3: ["datasets"],
  4: ["results", "experiments"],
  5: ["manuscript"],
};

const ALL_PROJECT_TABS: readonly ProjectTab[] = [
  "papers",
  "reading",
  "synthesis",
  "graph",
  "scout",
  "review",
  "datasets",
  "results",
  "experiments",
  "manuscript",
] as const;

function getStageForTab(tab: ProjectTab): ResearchStageId {
  switch (tab) {
    case "papers":
    case "reading":
    case "synthesis":
    case "graph":
      return 1;
    case "scout":
    case "review":
      return 2;
    case "datasets":
      return 3;
    case "results":
    case "experiments":
      return 4;
    case "manuscript":
      return 5;
  }
}

function getDefaultEpistemicModeForStage(stage: ResearchStageId): EpistemicMode {
  return stage <= 3 ? "exploration" : "grounded";
}

const ROLES: readonly ProjectPaperRole[] = ["core", "baseline", "survey", "related"] as const;
const MAX_COMPARE_MATRIX_PAPERS = 50;
const RECOMMENDED_REVIEW_ADDONS = [
  "community.brainstorming",
  "community.scientific-critical-thinking",
] as const;

function parseProjectTab(raw: string | null): ProjectTab {
  if (
    raw === "papers" ||
    raw === "reading" ||
    raw === "synthesis" ||
    raw === "review" ||
    raw === "graph" ||
    raw === "scout" ||
    raw === "datasets" ||
    raw === "results" ||
    raw === "experiments" ||
    raw === "manuscript"
  ) {
    return raw;
  }
  return "papers";
}

function parseArtifactPaperId(metadataJson: string | null | undefined): string | null {
  if (!metadataJson) return null;
  try {
    const parsed = JSON.parse(metadataJson) as { paperId?: unknown };
    return typeof parsed.paperId === "string" && parsed.paperId.trim()
      ? parsed.paperId.trim()
      : null;
  } catch {
    return null;
  }
}

export function ResearchProjectPage() {
  const { projectId } = useParams<{ projectId: string }>();
  return <ResearchProjectPageBody key={projectId ?? ""} projectId={projectId} />;
}

function ResearchProjectPageBody({ projectId }: { projectId: string | undefined }) {
  const [searchParams, setSearchParams] = useSearchParams();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const openTutor = useTutorDrawerStore((s) => s.openTutor);

  const activeTab = parseProjectTab(searchParams.get("tab"));
  const activeStage = getStageForTab(activeTab);

  // 5-Stage Epistemic Track, Memory Modal & 1-Click Agent Launchers
  const [epistemicOverride, setEpistemicOverride] = useState<EpistemicMode | null>(null);
  const [epistemicInspectorOpen, setEpistemicInspectorOpen] = useState(false);
  const [epistemicQuickText, setEpistemicQuickText] = useState("");
  const [lastEpistemicReport, setLastEpistemicReport] =
    useState<EpistemicValidationReport | null>(null);
  const [memoryModalOpen, setMemoryModalOpen] = useState(false);

  const [autoRunScoutToken, setAutoRunScoutToken] = useState(0);
  const [autoRunAdvisorToken, setAutoRunAdvisorToken] = useState(0);
  const [autoRunDatasetToken, setAutoRunDatasetToken] = useState(0);
  const [autoRunExperimentToken, setAutoRunExperimentToken] = useState(0);
  const [autoRunAuditorToken, setAutoRunAuditorToken] = useState(0);

  const consumeAutoRunScout = useCallback(() => setAutoRunScoutToken(0), []);
  const consumeAutoRunAdvisor = useCallback(() => setAutoRunAdvisorToken(0), []);
  const consumeAutoRunDataset = useCallback(() => setAutoRunDatasetToken(0), []);
  const consumeAutoRunExperiment = useCallback(() => setAutoRunExperimentToken(0), []);
  const consumeAutoRunAuditor = useCallback(() => setAutoRunAuditorToken(0), []);

  const setActiveTab = (tab: ProjectTab) => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.set("tab", tab);
        return next;
      },
      { replace: true },
    );
  };

  const handleSelectStage = (stage: ResearchStageId) => {
    if (STAGE_TABS[stage].includes(activeTab)) {
      return;
    }
    setActiveTab(STAGE_PRIMARY_TAB[stage]);
  };

  const [importModalOpen, setImportModalOpen] = useState(false);
  const [addLibraryPaperId, setAddLibraryPaperId] = useState("");
  const [addRole, setAddRole] = useState<ProjectPaperRole>("related");
  const [paperRoles, setPaperRoles] = useState<Record<string, ProjectPaperRole>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [ingestingPaperId, setIngestingPaperId] = useState<string | null>(null);

  // Reading tab state
  const [readingPaperId, setReadingPaperId] = useState("");
  const [readingDetail, setReadingDetail] = useState<"brief" | "standard" | "deep">("standard");
  const [readingAddons, setReadingAddons] = useState<string[]>([]);
  const [selectedArtifactByTab, setSelectedArtifactByTab] = useState<{
    reading: string | null;
    synthesis: string | null;
    review: string | null;
  }>({ reading: null, synthesis: null, review: null });
  const [exportModalArtifact, setExportModalArtifact] = useState<ArtifactSummary | null>(null);
  const [exportModalVenue, setExportModalVenue] = useState<AcademicVenue>("neurips");

  // Synthesis tab state
  const [synthesisPaperIds, setSynthesisPaperIds] = useState<string[]>([]);
  const synthesisInitializedRef = useRef(false);
  const [bibStyle, setBibStyle] = useState<CitationExportFormat>("gbt7714");
  const [synthesisAddons, setSynthesisAddons] = useState<string[]>([]);

  // Review tab state
  const [reviewPaperId, setReviewPaperId] = useState("");
  const [ideaScope, setIdeaScope] = useState<"research_project" | "paper">("research_project");
  const [reviewAddons, setReviewAddons] = useState<string[]>([]);
  const [reviewAddonsInitialized, setReviewAddonsInitialized] = useState(false);

  const [startingSkill, setStartingSkill] = useState<string | null>(null);

  const projectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
  });

  const projectPapersQuery = useQuery({
    queryKey: ["researchPapers", { projectId }],
    queryFn: async () =>
      (await api.researchPaperList({ projectId: projectId!, limit: 200, offset: 0 })) ?? {
        items: [],
        total: 0,
      },
    enabled: Boolean(projectId),
  });

  const allPapersQuery = useQuery({
    queryKey: ["researchPapers", { allForProjectPicker: true }],
    queryFn: async () =>
      (await api.researchPaperList({ limit: 200, offset: 0 })) ?? { items: [], total: 0 },
  });

  const projectArtifactsQuery = useQuery({
    queryKey: ["researchArtifacts", { projectId }],
    queryFn: async () => (await api.researchArtifactsList({ projectId: projectId! })) ?? [],
    enabled: Boolean(projectId),
  });

  const skillsQuery = useQuery({
    queryKey: ["skills"],
    queryFn: async () => (await api.skillList()) ?? [],
  });

  // Lightweight KPI & Charter summary queries (do not swallow errors into shared caches)
  const charterSummaryQuery = useQuery({
    queryKey: ["researchCharter", projectId],
    queryFn: () => researchWorkbenchApi.charterGet(projectId!),
    enabled: Boolean(projectId),
    retry: false,
  });

  const datasetSpecsSummaryQuery = useQuery({
    queryKey: ["researchDatasetSpecs", projectId],
    queryFn: async () => (await researchWorkbenchApi.datasetSpecsList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });

  const resultFactsSummaryQuery = useQuery({
    queryKey: ["researchResultFacts", projectId],
    queryFn: async () => (await researchWorkbenchApi.resultFactsList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });

  const experimentPlansSummaryQuery = useQuery({
    queryKey: ["researchExperimentPlans", projectId],
    queryFn: async () => (await researchWorkbenchApi.experimentPlansList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });

  const claimAuditsSummaryQuery = useQuery({
    queryKey: ["researchClaimAudits", projectId],
    queryFn: async () => (await researchWorkbenchApi.claimAuditsList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });

  const epistemicMode: EpistemicMode =
    epistemicOverride ?? getDefaultEpistemicModeForStage(activeStage);

  const handleSwitchEpistemicMode = async (nextMode: EpistemicMode) => {
    setEpistemicOverride(nextMode);
    if (!projectId) return;
    try {
      await researchWorkbenchApi.charterUpsert({
        projectId,
        epistemicMode: nextMode,
      });
      await qc.invalidateQueries({ queryKey: ["researchCharter", projectId] });
    } catch {
      // Local state already reflects override even when charter row is not initialized yet
    }
  };

  const validateEpistemicMutation = useMutation({
    mutationFn: (text: string) =>
      researchWorkbenchApi.validateEpistemic({
        projectId: projectId ?? null,
        mode: epistemicMode,
        text,
        outLang: i18n.language,
      }),
    onSuccess: (report) => {
      setLastEpistemicReport(report);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const project = useMemo(
    () => (projectsQuery.data ?? []).find((p) => p.id === projectId) ?? null,
    [projectId, projectsQuery.data],
  );

  const projectPapers = useMemo(
    () => projectPapersQuery.data?.items ?? [],
    [projectPapersQuery.data],
  );

  const availableToAdd = useMemo(() => {
    const inProj = new Set(projectPapers.map((p) => p.id));
    return (allPapersQuery.data?.items ?? []).filter((p) => !inProj.has(p.id));
  }, [allPapersQuery.data, projectPapers]);

  // Keep Reading & Review paper selections synced with projectPapers
  useEffect(() => {
    if (projectPapers.length === 0) {
      setReadingPaperId("");
      setReviewPaperId("");
      return;
    }
    if (!readingPaperId || !projectPapers.some((p) => p.id === readingPaperId)) {
      setReadingPaperId(projectPapers[0].id);
    }
    if (!reviewPaperId || !projectPapers.some((p) => p.id === reviewPaperId)) {
      setReviewPaperId(projectPapers[0].id);
    }
  }, [projectPapers, readingPaperId, reviewPaperId]);

  // Initialize Synthesis selection once per project load, then only prune removed papers
  useEffect(() => {
    if (projectPapers.length === 0) {
      synthesisInitializedRef.current = false;
      setSynthesisPaperIds((prev) => (prev.length === 0 ? prev : []));
      return;
    }
    if (!synthesisInitializedRef.current) {
      synthesisInitializedRef.current = true;
      setSynthesisPaperIds(
        projectPapers
          .slice(0, Math.min(MAX_COMPARE_MATRIX_PAPERS, projectPapers.length))
          .map((p) => p.id),
      );
      return;
    }
    setSynthesisPaperIds((prev) => {
      const valid = prev.filter((id) => projectPapers.some((p) => p.id === id));
      return valid.length === prev.length ? prev : valid;
    });
  }, [projectPapers]);

  // Default recommend enabled community.brainstorming / community.scientific-critical-thinking on Review tab
  useEffect(() => {
    if (reviewAddonsInitialized || !skillsQuery.data) return;
    const enabledSet = new Set(
      skillsQuery.data.filter((s) => s.enabled).map((s) => s.id),
    );
    const defaults = RECOMMENDED_REVIEW_ADDONS.filter((id) => enabledSet.has(id));
    if (defaults.length > 0) {
      setReviewAddons(defaults);
    }
    setReviewAddonsInitialized(true);
  }, [reviewAddonsInitialized, skillsQuery.data]);

  const readingPaper = useMemo(
    () => projectPapers.find((p) => p.id === readingPaperId) ?? projectPapers[0] ?? null,
    [projectPapers, readingPaperId],
  );
  const reviewPaper = useMemo(
    () => projectPapers.find((p) => p.id === reviewPaperId) ?? projectPapers[0] ?? null,
    [projectPapers, reviewPaperId],
  );

  const paperArtifactsQuery = useQuery({
    queryKey: ["researchArtifacts", { projectId, paperId: readingPaper?.id ?? null }],
    queryFn: async () =>
      (await api.researchArtifactsList({
        projectId: projectId ?? null,
        paperId: readingPaper?.id ?? null,
      })) ?? [],
    enabled: Boolean(readingPaper?.id),
  });

  const reviewPaperArtifactsQuery = useQuery({
    queryKey: ["researchArtifacts", { projectId, paperId: reviewPaper?.id ?? null, tab: "review" }],
    queryFn: async () =>
      (await api.researchArtifactsList({
        projectId: projectId ?? null,
        paperId: reviewPaper?.id ?? null,
      })) ?? [],
    enabled: Boolean(reviewPaper?.id),
  });

  const allArtifacts = useMemo(() => projectArtifactsQuery.data ?? [], [projectArtifactsQuery.data]);
  const readingArtifacts = useMemo(
    () => paperArtifactsQuery.data ?? [],
    [paperArtifactsQuery.data],
  );
  const synthesisArtifacts = useMemo(
    () =>
      allArtifacts.filter(
        (a) =>
          a.skillId === "ks.research.compare-matrix" ||
          a.skillId === "ks.research.literature-review",
      ),
    [allArtifacts],
  );
  const reviewArtifacts = useMemo(() => {
    const merged = new Map<string, ArtifactSummary>();
    for (const art of allArtifacts) {
      if (art.skillId === "ks.research.peer-review" || art.skillId === "ks.research.idea-spark") {
        merged.set(art.id, art);
      }
    }
    for (const art of reviewPaperArtifactsQuery.data ?? []) {
      if (art.skillId === "ks.research.peer-review" || art.skillId === "ks.research.idea-spark") {
        merged.set(art.id, art);
      }
    }
    return Array.from(merged.values());
  }, [allArtifacts, reviewPaperArtifactsQuery.data]);

  const effectiveSelectedArtifactId = useMemo(() => {
    if (activeTab === "reading") {
      const chosen = selectedArtifactByTab.reading;
      if (chosen && readingArtifacts.some((a) => a.id === chosen)) {
        return chosen;
      }
      return readingArtifacts[0]?.id ?? null;
    }
    if (activeTab === "synthesis") {
      const chosen = selectedArtifactByTab.synthesis;
      if (chosen && synthesisArtifacts.some((a) => a.id === chosen)) {
        return chosen;
      }
      return synthesisArtifacts[0]?.id ?? null;
    }
    if (activeTab === "review") {
      const chosen = selectedArtifactByTab.review;
      if (chosen && reviewArtifacts.some((a) => a.id === chosen)) {
        return chosen;
      }
      return reviewArtifacts[0]?.id ?? null;
    }
    return null;
  }, [activeTab, readingArtifacts, reviewArtifacts, selectedArtifactByTab, synthesisArtifacts]);

  const artifactDetailQuery = useQuery({
    queryKey: ["artifact", effectiveSelectedArtifactId],
    queryFn: () => api.artifactGet(effectiveSelectedArtifactId!),
    enabled: Boolean(effectiveSelectedArtifactId),
  });

  const bibPreviewQuery = useQuery({
    queryKey: ["synthesisBibPreview", synthesisPaperIds, bibStyle],
    queryFn: () =>
      api.researchCitationsExport({
        paperIds: synthesisPaperIds,
        format: bibStyle,
      }),
    enabled: activeTab === "synthesis" && synthesisPaperIds.length > 0,
  });

  const addPaperMutation = useMutation({
    mutationFn: ({ paperId, role }: { paperId: string; role: ProjectPaperRole }) =>
      api.researchProjectAddPaper(projectId!, paperId, role),
    onMutate: () => setActionError(null),
    onSuccess: async (_res, vars) => {
      setAddLibraryPaperId("");
      setPaperRoles((prev) => ({ ...prev, [vars.paperId]: vars.role }));
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const removePaperMutation = useMutation({
    mutationFn: (paperId: string) => api.researchProjectRemovePaper(projectId!, paperId),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const handleIngestPaperPdf = async (paperId: string, pdfUrl: string | null) => {
    if (ingestingPaperId) return;
    setIngestingPaperId(paperId);
    setActionError(null);
    try {
      await api.researchPaperIngestPdf({ paperId, pdfUrl });
      await qc.invalidateQueries({ queryKey: ["researchPapers"] });
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setIngestingPaperId(null);
    }
  };

  const runResearchSkill = async (req: RunSkillCommandArgs) => {
    if (startingSkill) return;
    setStartingSkill(req.skillId);
    setActionError(null);
    try {
      const task = await api.taskStartSkill(req, (ev) => {
        applyTaskEventToCache(qc, ev);
        if (ev.type === "completed") {
          if (ev.artifactId) {
            const completedId = ev.artifactId;
            if (
              req.skillId === "ks.research.compare-matrix" ||
              req.skillId === "ks.research.literature-review"
            ) {
              setSelectedArtifactByTab((prev) => ({ ...prev, synthesis: completedId }));
            } else if (
              req.skillId === "ks.research.peer-review" ||
              req.skillId === "ks.research.idea-spark"
            ) {
              setSelectedArtifactByTab((prev) => ({ ...prev, review: completedId }));
            } else {
              setSelectedArtifactByTab((prev) => ({ ...prev, reading: completedId }));
            }
          }
          void Promise.all([
            qc.invalidateQueries({ queryKey: ["researchArtifacts"] }),
            qc.invalidateQueries({ queryKey: ["researchPapers"] }),
            qc.invalidateQueries({ queryKey: ["researchPaperByMaterial"] }),
            qc.invalidateQueries({ queryKey: ["researchProjects"] }),
          ]);
        }
      });
      openDrawer(task.id);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setStartingSkill(null);
    }
  };

  const tldr = useMemo(
    () => parsePaperTldrJson(readingPaper?.tldrJson),
    [readingPaper?.tldrJson],
  );

  if (projectsQuery.isLoading) {
    return (
      <div className="py-12 text-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (!project) {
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

  const pdfReadyCount = projectPapers.filter((p) => Boolean(p.materialId)).length;
  const activeArtifactDetail = artifactDetailQuery.data;

  const charterStatus = charterSummaryQuery.data?.status ?? "draft";
  const charterTargetVenue = normalizeAcademicVenue(
    charterSummaryQuery.data?.targetVenue ?? "neurips",
  );
  const datasetSpecsSummary = datasetSpecsSummaryQuery.data ?? [];
  const validatedDatasetsCount = datasetSpecsSummary.filter(
    (d) => d.status === "validated" || d.status === "frozen",
  ).length;
  const observedFactsCount = (resultFactsSummaryQuery.data ?? []).filter(
    (f) => f.status === "observed",
  ).length;
  const experimentPlansCount = (experimentPlansSummaryQuery.data ?? []).length;
  const claimAuditsSummary = claimAuditsSummaryQuery.data ?? [];
  const supportedClaimsCount = claimAuditsSummary.filter(
    (c) => c.auditStatus === "supported",
  ).length;

  const renderStageMeta = (stage: ResearchStageId) => {
    switch (stage) {
      case 1:
        return {
          num: t("researchStages.stage1.num"),
          title: t("researchStages.stage1.title"),
          short: t("researchStages.stage1.short"),
          desc: t("researchStages.stage1.desc"),
          kpi: t("researchStages.kpiPapers", {
            total: projectPapers.length,
            pdfs: pdfReadyCount,
          }),
          ctaLabel: t("researchStages.launchScoutCta"),
        };
      case 2:
        return {
          num: t("researchStages.stage2.num"),
          title: t("researchStages.stage2.title"),
          short: t("researchStages.stage2.short"),
          desc: t("researchStages.stage2.desc"),
          kpi:
            charterStatus === "locked"
              ? t("researchStages.kpiCharterLocked")
              : t("researchStages.kpiCharterDraft"),
          ctaLabel: t("researchStages.launchAdvisorCta"),
        };
      case 3:
        return {
          num: t("researchStages.stage3.num"),
          title: t("researchStages.stage3.title"),
          short: t("researchStages.stage3.short"),
          desc: t("researchStages.stage3.desc"),
          kpi: t("researchStages.kpiDatasets", {
            validated: validatedDatasetsCount,
            total: datasetSpecsSummary.length,
          }),
          ctaLabel: t("researchStages.launchDatasetCta"),
        };
      case 4:
        return {
          num: t("researchStages.stage4.num"),
          title: t("researchStages.stage4.title"),
          short: t("researchStages.stage4.short"),
          desc: t("researchStages.stage4.desc"),
          kpi: t("researchStages.kpiFacts", {
            observed: observedFactsCount,
            plans: experimentPlansCount,
          }),
          ctaLabel: t("researchStages.launchExperimentCta"),
        };
      case 5:
        return {
          num: t("researchStages.stage5.num"),
          title: t("researchStages.stage5.title"),
          short: t("researchStages.stage5.short"),
          desc: t("researchStages.stage5.desc"),
          kpi: t("researchStages.kpiClaims", {
            supported: supportedClaimsCount,
            total: claimAuditsSummary.length,
          }),
          ctaLabel: t("researchStages.launchAuditorCta"),
        };
    }
  };

  const handleStageQuickAgentLaunch = (stage: ResearchStageId) => {
    switch (stage) {
      case 1:
        setActiveTab("scout");
        setAutoRunScoutToken((n) => n + 1);
        break;
      case 2:
        setActiveTab("scout");
        setAutoRunAdvisorToken((n) => n + 1);
        break;
      case 3:
        setActiveTab("datasets");
        setAutoRunDatasetToken((n) => n + 1);
        break;
      case 4:
        setActiveTab("experiments");
        setAutoRunExperimentToken((n) => n + 1);
        break;
      case 5:
        setActiveTab("manuscript");
        setAutoRunAuditorToken((n) => n + 1);
        break;
    }
  };

  const currentStageMeta = renderStageMeta(activeStage);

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
              onClick={() => setMemoryModalOpen(true)}
            >
              <Brain className="size-4 text-primary" />
              {t("agentMemory.triggerBtn")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="project-import-papers-btn"
              onClick={() => setImportModalOpen(true)}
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
              {t("research.projects.statsPapers", { count: projectPapers.length })}
            </Badge>
            <Badge className="border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300">
              {t("research.projects.statsFinished", { count: project.finishedCount })}
            </Badge>
            <Badge className="border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300">
              {t("research.projects.statsPdfs", { count: pdfReadyCount })}
            </Badge>
          </div>
        </div>
      </div>

      {/* 5-Stage Progressive Research Lifecycle Stepper */}
      <div className="ks-glass-chrome space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-3.5">
        <nav
          aria-label={t("researchStages.navAriaLabel")}
          data-testid="research-stage-nav"
          className="grid gap-2 sm:grid-cols-2 lg:grid-cols-5"
        >
          {([1, 2, 3, 4, 5] as const).map((stageId) => {
            const meta = renderStageMeta(stageId);
            const isActiveStage = activeStage === stageId;
            return (
              <button
                key={stageId}
                type="button"
                data-testid={`research-stage-${stageId}`}
                data-active={isActiveStage ? "true" : "false"}
                aria-current={isActiveStage ? "step" : undefined}
                onClick={() => handleSelectStage(stageId)}
                className={cn(
                  "flex flex-col items-start gap-1 rounded-xl border px-3 py-2.5 text-left transition-all",
                  isActiveStage
                    ? "ks-glass-pill border-primary/45 bg-primary/12 text-foreground shadow-xs"
                    : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:border-primary/30 hover:text-foreground",
                )}
              >
                <div className="flex w-full items-center justify-between gap-1.5">
                  <span className="text-xs font-semibold text-foreground">{meta.short}</span>
                </div>
                <span className="text-[11px] opacity-85">{meta.kpi}</span>
              </button>
            );
          })}
        </nav>

        {/* Active Stage Action Bar + Dual-Track EpistemicMode Switcher & Inspector */}
        <div className="ks-glass-surface flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--ks-glass-border)] px-3.5 py-2.5 text-xs">
          <div className="min-w-0 space-y-0.5">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-semibold text-foreground">{currentStageMeta.short}</span>
              <Badge className="border-primary/30 bg-primary/10 text-[10px] text-primary">
                {currentStageMeta.kpi}
              </Badge>
            </div>
            <p className="text-[11px] text-muted-foreground">{currentStageMeta.desc}</p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {/* Dual-Track EpistemicMode Pill Switcher */}
            <div
              data-testid="epistemic-mode-switcher"
              data-mode={epistemicMode}
              title={
                epistemicMode === "exploration"
                  ? t("epistemic.explorationDesc")
                  : t("epistemic.groundedDesc")
              }
              className="ks-glass-surface inline-flex items-center rounded-xl border border-[var(--ks-glass-border)] p-0.5"
            >
              <button
                type="button"
                data-testid="epistemic-mode-exploration"
                aria-pressed={epistemicMode === "exploration"}
                onClick={() => void handleSwitchEpistemicMode("exploration")}
                className={cn(
                  "inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-medium transition-colors",
                  epistemicMode === "exploration"
                    ? "ks-glass-pill bg-amber-500/15 text-amber-800 dark:text-amber-300"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <Compass className="size-3" />
                <span>{t("epistemic.explorationShort")}</span>
              </button>
              <button
                type="button"
                data-testid="epistemic-mode-grounded"
                aria-pressed={epistemicMode === "grounded"}
                onClick={() => void handleSwitchEpistemicMode("grounded")}
                className={cn(
                  "inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-medium transition-colors",
                  epistemicMode === "grounded"
                    ? "ks-glass-pill bg-emerald-500/15 text-emerald-800 dark:text-emerald-300"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <ShieldCheck className="size-3" />
                <span>{t("epistemic.groundedShort")}</span>
              </button>
            </div>

            {/* Epistemic Guard Inspector Trigger + Popover */}
            <div className="relative">
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="epistemic-inspector-trigger"
                onClick={() => setEpistemicInspectorOpen((v) => !v)}
              >
                {lastEpistemicReport ? (
                  lastEpistemicReport.passed ? (
                    <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <ShieldAlert className="size-3.5 text-rose-600 dark:text-rose-400" />
                  )
                ) : (
                  <ShieldCheck className="size-3.5 text-primary" />
                )}
                <span>
                  {lastEpistemicReport
                    ? lastEpistemicReport.passed
                      ? t("epistemic.passedBadge")
                      : t("epistemic.blockedBadge", { errors: lastEpistemicReport.errorCount })
                    : t("epistemic.inspectorBtn")}
                </span>
              </Button>

              {epistemicInspectorOpen && (
                <div
                  role="dialog"
                  aria-label={t("epistemic.inspectorTitle")}
                  data-testid="epistemic-inspector-popover"
                  className="ks-glass-dense absolute right-0 top-full z-40 mt-2 w-96 max-w-[90vw] space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4 text-xs shadow-xl"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-semibold text-foreground">
                      {t("epistemic.inspectorTitle")}
                    </span>
                    <button
                      type="button"
                      aria-label={t("common.close")}
                      onClick={() => setEpistemicInspectorOpen(false)}
                      className="rounded p-0.5 text-muted-foreground hover:bg-accent/60"
                    >
                      <X className="size-3.5" />
                    </button>
                  </div>

                  <p className="text-[11px] leading-relaxed text-muted-foreground">
                    {epistemicMode === "exploration"
                      ? t("epistemic.explorationDesc")
                      : t("epistemic.groundedDesc")}
                  </p>

                  <div className="space-y-2">
                    <Textarea
                      rows={3}
                      data-testid="epistemic-validate-input"
                      value={epistemicQuickText}
                      onChange={(e) => setEpistemicQuickText(e.target.value)}
                      placeholder={t("epistemic.quickCheckPlaceholder")}
                      className="text-xs"
                    />
                    <div className="flex justify-end">
                      <Button
                        type="button"
                        size="sm"
                        data-testid="epistemic-validate-btn"
                        disabled={
                          !epistemicQuickText.trim() || validateEpistemicMutation.isPending
                        }
                        onClick={() => validateEpistemicMutation.mutate(epistemicQuickText)}
                      >
                        {validateEpistemicMutation.isPending && (
                          <Loader2 className="size-3.5 animate-spin" />
                        )}
                        {validateEpistemicMutation.isPending
                          ? t("epistemic.validating")
                          : t("epistemic.validateBtn")}
                      </Button>
                    </div>
                  </div>

                  {lastEpistemicReport && (
                    <div
                      data-testid="epistemic-validation-report"
                      className="ks-glass-surface space-y-2 rounded-xl border border-[var(--ks-glass-border)] p-3"
                    >
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge
                          className={
                            lastEpistemicReport.passed
                              ? "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
                              : "border-rose-500/40 bg-rose-500/12 text-rose-700 dark:text-rose-300"
                          }
                        >
                          {lastEpistemicReport.passed
                            ? t("epistemic.passedBadge")
                            : t("epistemic.blockedBadge", {
                                errors: lastEpistemicReport.errorCount,
                              })}
                        </Badge>
                        {lastEpistemicReport.warningCount > 0 && (
                          <Badge className="border-amber-500/40 bg-amber-500/12 text-amber-800 dark:text-amber-300">
                            {t("epistemic.warningsBadge", {
                              warnings: lastEpistemicReport.warningCount,
                            })}
                          </Badge>
                        )}
                      </div>

                      {lastEpistemicReport.violations.length === 0 ? (
                        <p className="text-[11px] text-emerald-700 dark:text-emerald-300">
                          {t("epistemic.noViolations")}
                        </p>
                      ) : (
                        <ul className="max-h-32 list-disc space-y-1 overflow-y-auto pl-4 text-[11px]">
                          {lastEpistemicReport.violations.map((v, idx) => (
                            <li key={`${v.code}-${idx}`} data-testid={`epistemic-violation-${v.code}`}>
                              <span className="mr-1 font-mono font-semibold">[{v.code}]</span>
                              <span>{v.message}</span>
                            </li>
                          ))}
                        </ul>
                      )}

                      {lastEpistemicReport.sanitizedText && (
                        <div className="space-y-1">
                          <div className="text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                            {t("epistemic.sanitizedPreviewLabel")}
                          </div>
                          <pre className="ks-glass-field max-h-28 overflow-auto whitespace-pre-wrap rounded-lg p-2 font-mono text-[11px]">
                            {lastEpistemicReport.sanitizedText}
                          </pre>
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}
            </div>

            {/* 1-Click Specialized Agent CTA */}
            <Button
              type="button"
              size="sm"
              data-testid="stage-launch-agent-btn"
              onClick={() => handleStageQuickAgentLaunch(activeStage)}
            >
              {activeStage === 3 ? (
                <Database className="size-3.5" />
              ) : activeStage === 4 ? (
                <FlaskConical className="size-3.5" />
              ) : (
                <Sparkles className="size-3.5" />
              )}
              {currentStageMeta.ctaLabel}
            </Button>
          </div>
        </div>

        {/* Contextual Sub-View Pill Strip (Preserves ALL project-tab-* test IDs!) */}
        <div
          role="tablist"
          aria-label={t("researchStages.subViewsLabel")}
          className="ks-glass-surface flex flex-wrap items-center gap-1 rounded-xl border border-[var(--ks-glass-border)] p-1 text-xs"
        >
          {ALL_PROJECT_TABS.map((tabKey) => {
            const isWorkbenchTab =
              tabKey === "scout" ||
              tabKey === "datasets" ||
              tabKey === "results" ||
              tabKey === "experiments" ||
              tabKey === "manuscript";
            const belongsToActiveStage = STAGE_TABS[activeStage].includes(tabKey);
            return (
              <button
                key={tabKey}
                type="button"
                role="tab"
                aria-selected={activeTab === tabKey}
                data-testid={`project-tab-${tabKey}`}
                onClick={() => setActiveTab(tabKey)}
                className={cn(
                  "rounded-lg px-2.5 py-1.5 font-medium transition-colors",
                  activeTab === tabKey
                    ? "ks-glass-pill bg-primary/15 text-primary shadow-xs"
                    : belongsToActiveStage
                      ? "text-foreground/90 hover:bg-accent/50 hover:text-foreground"
                      : "text-muted-foreground/75 hover:bg-accent/35 hover:text-foreground",
                )}
              >
                {isWorkbenchTab
                  ? t(`researchWorkbench.tabs.${tabKey}`)
                  : t(`research.workspace.tabs.${tabKey}`)}
              </button>
            );
          })}
        </div>
      </div>

      {actionError && (
        <div
          role="alert"
          data-testid="project-action-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError}
        </div>
      )}

      {/* TAB 1: PAPERS */}
      {activeTab === "papers" && (
        <div className="space-y-4" data-testid="project-papers-tab">
          <Card>
            <CardContent className="flex flex-wrap items-center gap-2 pt-4 text-xs">
              <span className="font-medium text-muted-foreground">
                {t("research.workspace.addPaper")}:
              </span>
              <Select
                data-testid="project-add-paper-select"
                value={addLibraryPaperId}
                onChange={(e) => setAddLibraryPaperId(e.target.value)}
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
                onChange={(e) => setAddRole(e.target.value as ProjectPaperRole)}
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
                disabled={!addLibraryPaperId || addPaperMutation.isPending}
                onClick={() =>
                  addPaperMutation.mutate({ paperId: addLibraryPaperId, role: addRole })
                }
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
                const role =
                  paperRoles[paper.id] ?? paper.projectRoles?.[project.id] ?? "related";
                return (
                  <Card key={paper.id} data-testid={`project-paper-${paper.id}`}>
                    <CardContent className="flex flex-wrap items-center justify-between gap-3 pt-4 text-xs">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-sm font-semibold text-foreground">
                            {paper.title}
                          </span>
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
                          onChange={(e) =>
                            addPaperMutation.mutate({
                              paperId: paper.id,
                              role: e.target.value as ProjectPaperRole,
                            })
                          }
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
                            onClick={() => void handleIngestPaperPdf(paper.id, paper.pdfUrl)}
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
                          onClick={() => removePaperMutation.mutate(paper.id)}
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
      )}

      {/* TAB 2: DEEP READING */}
      {activeTab === "reading" && (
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
                        onChange={(e) => setReadingPaperId(e.target.value)}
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
                          setReadingDetail(e.target.value as "brief" | "standard" | "deep")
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
                    onChange={setReadingAddons}
                    compact
                  />

                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      size="sm"
                      data-testid="reading-run-quick-card"
                      disabled={Boolean(startingSkill)}
                      onClick={() =>
                        void runResearchSkill({
                          skillId: "ks.research.quick-card",
                          scopeKind: "paper",
                          scopeId: readingPaper.id,
                          paperId: readingPaper.id,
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
                        void runResearchSkill({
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
                        void runResearchSkill({
                          skillId: "ks.research.bilingual-digest",
                          scopeKind: "paper",
                          scopeId: readingPaper.id,
                          paperId: readingPaper.id,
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
                        onClick={() =>
                          setSelectedArtifactByTab((prev) => ({ ...prev, reading: art.id }))
                        }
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
                      onClick={() => {
                        setExportModalVenue(charterTargetVenue);
                        setExportModalArtifact(activeArtifactDetail.summary);
                      }}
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
                        researchProjectId: project.id,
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
      )}

      {/* TAB 3: SYNTHESIS (COMPARE MATRIX & LITERATURE REVIEW) */}
      {activeTab === "synthesis" && (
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
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() =>
                      setSynthesisPaperIds(
                        projectPapers
                          .slice(0, MAX_COMPARE_MATRIX_PAPERS)
                          .map((p) => p.id),
                      )
                    }
                  >
                    {t("research.workspace.synthesis.selectAll")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => setSynthesisPaperIds([])}
                  >
                    {t("research.workspace.synthesis.clearSelection")}
                  </Button>
                </div>
              </div>

              <div className="grid gap-1.5 sm:grid-cols-2">
                {projectPapers.map((p) => (
                  <label
                    key={p.id}
                    className="flex cursor-pointer items-center gap-2 rounded-md border border-border px-2.5 py-1.5 hover:bg-accent/40"
                  >
                    <input
                      type="checkbox"
                      data-testid={`synthesis-select-${p.id}`}
                      checked={synthesisPaperIds.includes(p.id)}
                      onChange={() =>
                        setSynthesisPaperIds((prev) =>
                          prev.includes(p.id)
                            ? prev.filter((id) => id !== p.id)
                            : [...prev, p.id],
                        )
                      }
                      className="size-4 shrink-0 accent-primary"
                    />
                    <span className="truncate">{p.title}</span>
                  </label>
                ))}
              </div>

              <SkillAddonSelector
                stage="research"
                scopeKind="research_project"
                selectedIds={synthesisAddons}
                onChange={setSynthesisAddons}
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
                      void runResearchSkill({
                        skillId: "ks.research.compare-matrix",
                        scopeKind: "research_project",
                        scopeId: project.id,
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
                    onChange={(e) => setBibStyle(e.target.value as CitationExportFormat)}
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
                      void runResearchSkill({
                        skillId: "ks.research.literature-review",
                        scopeKind: "research_project",
                        scopeId: project.id,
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
          {bibPreviewQuery.data?.content && (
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
                    value={bibPreviewQuery.data.content}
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
                  variant={effectiveSelectedArtifactId === art.id ? "default" : "outline"}
                  onClick={() =>
                    setSelectedArtifactByTab((prev) => ({ ...prev, synthesis: art.id }))
                  }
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
                projectId={project.id}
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
                    onClick={() => {
                      setExportModalVenue(charterTargetVenue);
                      setExportModalArtifact(activeArtifactDetail.summary);
                    }}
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
                      researchProjectId: project.id,
                      materialId: activeArtifactDetail.summary.materialId,
                      artifactId: activeArtifactDetail.summary.id,
                      label: activeArtifactDetail.summary.title,
                    }}
                  />
                </CardContent>
              </Card>
            ))}
        </div>
      )}

      {/* TAB 4: PEER REVIEW, REPRO CHECKLIST & IDEA SPARK */}
      {activeTab === "review" && (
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
                        onChange={(e) => setReviewPaperId(e.target.value)}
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
                          setIdeaScope(e.target.value as "research_project" | "paper")
                        }
                      >
                        <option value="research_project">
                          {t("research.workspace.review.ideaScopeProject", {
                            count: projectPapers.length,
                          })}
                        </option>
                        <option value="paper">
                          {t("research.workspace.review.ideaScopePaper")}
                        </option>
                      </Select>
                    </div>
                  </div>

                  <SkillAddonSelector
                    stage="research"
                    scopeKind={ideaScope}
                    selectedIds={reviewAddons}
                    onChange={setReviewAddons}
                    compact
                  />

                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      size="sm"
                      data-testid="review-run-peer-review-btn"
                      disabled={Boolean(startingSkill)}
                      onClick={() =>
                        void runResearchSkill({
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
                        void runResearchSkill({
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
                        void runResearchSkill({
                          skillId: "ks.research.idea-spark",
                          scopeKind: ideaScope,
                          scopeId: ideaScope === "research_project" ? project.id : reviewPaper.id,
                          paperId: ideaScope === "paper" ? reviewPaper.id : null,
                          paperIds:
                            ideaScope === "research_project"
                              ? projectPapers.map((p) => p.id)
                              : null,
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
                  void runResearchSkill({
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
                      onClick={() =>
                        setSelectedArtifactByTab((prev) => ({ ...prev, review: art.id }))
                      }
                    >
                      {art.title}
                    </Button>
                  ))}
              </div>

              {activeArtifactDetail &&
                reviewArtifacts.some((a) => a.id === activeArtifactDetail.summary.id) && (
                  <Card data-testid="review-artifact-viewer">
                    <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-2">
                      <CardTitle className="text-base">
                        {activeArtifactDetail.summary.title}
                      </CardTitle>
                      <div className="flex items-center gap-2">
                        {activeArtifactDetail.summary.skillId === "ks.research.peer-review" && (
                          <Button
                            type="button"
                            size="sm"
                            data-testid="simulate-rebuttal-btn"
                            onClick={() => {
                              const artifactPaperId = parseArtifactPaperId(
                                activeArtifactDetail.metadataJson,
                              );
                              const matchedPaper = artifactPaperId
                                ? projectPapers.find((p) => p.id === artifactPaperId) ?? null
                                : reviewPaper;
                              openTutor(
                                {
                                  scopeType: "paper",
                                  scopeId: artifactPaperId ?? reviewPaper.id,
                                  materialId:
                                    matchedPaper?.materialId ??
                                    activeArtifactDetail.summary.materialId ??
                                    null,
                                  artifactId: activeArtifactDetail.summary.id,
                                  label:
                                    matchedPaper?.title ?? activeArtifactDetail.summary.title,
                                },
                                { draftPrompt: t("research.workspace.review.rebuttalPrompt") },
                              );
                            }}
                          >
                            <MessageSquare className="size-3.5" />
                            {t("research.workspace.review.simulateRebuttal")}
                          </Button>
                        )}
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          onClick={() => {
                            setExportModalVenue(charterTargetVenue);
                            setExportModalArtifact(activeArtifactDetail.summary);
                          }}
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
                          researchProjectId: project.id,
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
      )}

      {/* TAB 5: CITATION GRAPH */}
      {activeTab === "graph" && (
        <div data-testid="project-graph-tab">
          <CitationGraphView projectId={project.id} papers={projectPapers} />
        </div>
      )}

      {/* TAB 6: LITERATURE SCOUT, PRISMA & EVIDENCE MATRIX */}
      {activeTab === "scout" && (
        <div data-testid="project-scout-tab">
          <WorkbenchScoutPanel
            projectId={project.id}
            projectPapers={projectPapers}
            epistemicMode={epistemicMode}
            onEpistemicReport={setLastEpistemicReport}
            autoRunScoutToken={autoRunScoutToken}
            onConsumeAutoRunScout={consumeAutoRunScout}
            autoRunAdvisorToken={autoRunAdvisorToken}
            onConsumeAutoRunAdvisor={consumeAutoRunAdvisor}
          />
        </div>
      )}

      {/* STAGE 3 TAB: DATASET ARCHITECTURE & CURATION */}
      {activeTab === "datasets" && (
        <div data-testid="project-datasets-tab">
          <WorkbenchDatasetPanel
            projectId={project.id}
            epistemicMode={epistemicMode}
            onEpistemicReport={setLastEpistemicReport}
            autoRunToken={autoRunDatasetToken}
            onConsumeAutoRun={consumeAutoRunDataset}
          />
        </div>
      )}

      {/* TAB 7: DETERMINISTIC RESULT FACTS */}
      {activeTab === "results" && (
        <div data-testid="project-results-tab">
          <WorkbenchResultsPanel projectId={project.id} />
        </div>
      )}

      {/* STAGE 4 TAB: EXPERIMENT MATRIX & EMPIRICAL ATTRIBUTION */}
      {activeTab === "experiments" && (
        <div data-testid="project-experiments-tab">
          <WorkbenchExperimentPanel
            projectId={project.id}
            epistemicMode={epistemicMode}
            onEpistemicReport={setLastEpistemicReport}
            autoRunToken={autoRunExperimentToken}
            onConsumeAutoRun={consumeAutoRunExperiment}
          />
        </div>
      )}

      {/* TAB 8: SECTIONED MANUSCRIPT & CLAIM AUDITOR */}
      {activeTab === "manuscript" && (
        <div data-testid="project-manuscript-tab">
          <WorkbenchManuscriptPanel
            projectId={project.id}
            epistemicMode={epistemicMode}
            onEpistemicReport={setLastEpistemicReport}
            autoRunAuditorToken={autoRunAuditorToken}
            onConsumeAutoRunAuditor={consumeAutoRunAuditor}
            onExportCompiledArtifact={(artifact, venue) => {
              setExportModalVenue(venue);
              setExportModalArtifact(artifact);
            }}
          />
        </div>
      )}

      <AgentMemoryModal
        isOpen={memoryModalOpen}
        onClose={() => setMemoryModalOpen(false)}
        defaultScopeKind="research_project"
        defaultScopeId={project.id}
        scopeTitle={project.title}
      />

      <PaperImportModal
        isOpen={importModalOpen}
        onClose={() => setImportModalOpen(false)}
        defaultProjectId={project.id}
      />

      <ExportModal
        isOpen={Boolean(exportModalArtifact)}
        onClose={() => setExportModalArtifact(null)}
        artifacts={exportModalArtifact ? [exportModalArtifact] : []}
        projectId={project.id}
        defaultVenue={exportModalVenue}
        availableFormats={["markdown", "markdown_zip", "docx", "pdf", "html", "latex_zip"]}
      />
    </div>
  );
}
