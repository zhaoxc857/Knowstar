import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type AcademicVenue,
  type ArtifactDetail,
  type ArtifactSummary,
  type CitationExportFormat,
  type PaperView,
  type ProjectPaperRole,
  type RunSkillCommandArgs,
} from "@/lib/ipc";
import {
  buildResearchProjectSearchParams,
  invalidateResearchCharterMutation,
  invalidateResearchPaperMutation,
  invalidateResearchProjectMutation,
  invalidateResearchTaskOutput,
  type ResearchProjectDeepLinkTarget,
} from "@/lib/researchCacheSync";
import {
  normalizeAcademicVenue,
  researchWorkbenchApi,
  type EpistemicMode,
  type EpistemicValidationReport,
} from "@/lib/researchWorkbenchIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import type { ResearchStepperLiveCounts } from "./ResearchStageStepper";
import {
  MAX_COMPARE_MATRIX_PAPERS,
  RECOMMENDED_REVIEW_ADDONS,
  STAGE_PRIMARY_TAB,
  STAGE_TABS,
  getDefaultEpistemicModeForStage,
  getStageForTab,
  parseArtifactPaperId,
  parseProjectTab,
  type ProjectTab,
  type ResearchStageId,
  type ResearchStageMeta,
} from "./types";

export function useResearchProjectWorkspace(projectId: string | undefined) {
  const [searchParams, setSearchParams] = useSearchParams();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const openTutor = useTutorDrawerStore((s) => s.openTutor);

  const activeTab = parseProjectTab(searchParams.get("tab"));
  const activeStage = getStageForTab(activeTab);
  const urlPaperId = searchParams.get("paperId")?.trim() || null;
  const urlArtifactId = searchParams.get("artifact")?.trim() || null;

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

  const navigateToProjectTarget = useCallback(
    (target: ResearchProjectDeepLinkTarget) => {
      setSearchParams((prev) => buildResearchProjectSearchParams(prev, target), {
        replace: true,
      });
    },
    [setSearchParams],
  );

  const setActiveTab = useCallback(
    (tab: ProjectTab) => {
      setSearchParams((prev) => buildResearchProjectSearchParams(prev, { tab }), {
        replace: true,
      });
    },
    [setSearchParams],
  );

  const handleSelectStage = (stage: ResearchStageId) => {
    if (STAGE_TABS[stage].includes(activeTab)) return;
    setActiveTab(STAGE_PRIMARY_TAB[stage]);
  };

  const [importModalOpen, setImportModalOpen] = useState(false);
  const [addLibraryPaperId, setAddLibraryPaperId] = useState("");
  const [addRole, setAddRole] = useState<ProjectPaperRole>("related");
  const [paperRoles, setPaperRoles] = useState<Record<string, ProjectPaperRole>>({});
  const [actionError, setActionError] = useState<string | null>(null);
  const [ingestingPaperId, setIngestingPaperId] = useState<string | null>(null);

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

  const [synthesisPaperIds, setSynthesisPaperIds] = useState<string[]>([]);
  const synthesisInitializedRef = useRef(false);
  const [bibStyle, setBibStyle] = useState<CitationExportFormat>("gbt7714");
  const [synthesisAddons, setSynthesisAddons] = useState<string[]>([]);

  const [reviewPaperId, setReviewPaperId] = useState("");
  const [ideaScope, setIdeaScope] = useState<"research_project" | "paper">("research_project");
  const [reviewAddons, setReviewAddons] = useState<string[]>([]);
  const [reviewAddonsInitialized, setReviewAddonsInitialized] = useState(false);
  const [startingSkill, setStartingSkill] = useState<string | null>(null);

  // Core queries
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

  // Lightweight KPI & Charter summary queries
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
  const screeningSummaryQuery = useQuery({
    queryKey: ["researchScreening", projectId],
    queryFn: async () => (await researchWorkbenchApi.screeningList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });
  const evidenceSummaryQuery = useQuery({
    queryKey: ["researchEvidence", projectId],
    queryFn: async () => (await researchWorkbenchApi.evidenceList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });
  const manuscriptSummaryQuery = useQuery({
    queryKey: ["researchManuscript", projectId],
    queryFn: async () => (await researchWorkbenchApi.manuscriptList(projectId!)) ?? [],
    enabled: Boolean(projectId),
    retry: false,
  });

  const epistemicMode: EpistemicMode =
    epistemicOverride ?? getDefaultEpistemicModeForStage(activeStage);

  const handleSwitchEpistemicMode = async (nextMode: EpistemicMode) => {
    setEpistemicOverride(nextMode);
    if (!projectId) return;
    try {
      await researchWorkbenchApi.charterUpsert({ projectId, epistemicMode: nextMode });
      await invalidateResearchCharterMutation(qc, projectId);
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
    onSuccess: (report) => setLastEpistemicReport(report),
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

  const lastAppliedPaperDeepLinkRef = useRef<string | null>(null);

  useEffect(() => {
    if (projectPapers.length === 0) {
      setReadingPaperId("");
      setReviewPaperId("");
      return;
    }

    const deepLinkToken = urlPaperId ? `${activeTab}:${urlPaperId}` : null;
    if (
      urlPaperId &&
      deepLinkToken !== lastAppliedPaperDeepLinkRef.current &&
      projectPapers.some((p) => p.id === urlPaperId)
    ) {
      lastAppliedPaperDeepLinkRef.current = deepLinkToken;
      if (activeTab === "reading" || activeTab === "papers") {
        setReadingPaperId(urlPaperId);
      }
      if (activeTab === "review") {
        setReviewPaperId(urlPaperId);
      }
    } else if (!urlPaperId) {
      lastAppliedPaperDeepLinkRef.current = null;
    }

    if (!readingPaperId || !projectPapers.some((p) => p.id === readingPaperId)) {
      const preferredReading =
        (activeTab === "reading" || activeTab === "papers") &&
        urlPaperId &&
        projectPapers.some((p) => p.id === urlPaperId)
          ? urlPaperId
          : projectPapers[0].id;
      setReadingPaperId(preferredReading);
    }
    if (!reviewPaperId || !projectPapers.some((p) => p.id === reviewPaperId)) {
      const preferredReview =
        activeTab === "review" && urlPaperId && projectPapers.some((p) => p.id === urlPaperId)
          ? urlPaperId
          : projectPapers[0].id;
      setReviewPaperId(preferredReview);
    }
  }, [activeTab, projectPapers, readingPaperId, reviewPaperId, urlPaperId]);

  useEffect(() => {
    if (
      !urlArtifactId ||
      (activeTab !== "reading" && activeTab !== "synthesis" && activeTab !== "review")
    ) {
      return;
    }
    setSelectedArtifactByTab((prev) =>
      prev[activeTab] === urlArtifactId ? prev : { ...prev, [activeTab]: urlArtifactId },
    );
  }, [activeTab, urlArtifactId]);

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

  useEffect(() => {
    if (reviewAddonsInitialized || !skillsQuery.data) return;
    const enabledSet = new Set(skillsQuery.data.filter((s) => s.enabled).map((s) => s.id));
    const defaults = RECOMMENDED_REVIEW_ADDONS.filter((id) => enabledSet.has(id));
    if (defaults.length > 0) setReviewAddons(defaults);
    setReviewAddonsInitialized(true);
  }, [reviewAddonsInitialized, skillsQuery.data]);

  const readingPaper = useMemo(() => {
    if (
      activeTab === "reading" &&
      urlPaperId &&
      projectPapers.some((p) => p.id === urlPaperId) &&
      (!readingPaperId || lastAppliedPaperDeepLinkRef.current !== `reading:${urlPaperId}`)
    ) {
      return projectPapers.find((p) => p.id === urlPaperId) ?? projectPapers[0] ?? null;
    }
    return projectPapers.find((p) => p.id === readingPaperId) ?? projectPapers[0] ?? null;
  }, [activeTab, projectPapers, readingPaperId, urlPaperId]);
  const reviewPaper = useMemo(() => {
    if (
      activeTab === "review" &&
      urlPaperId &&
      projectPapers.some((p) => p.id === urlPaperId) &&
      (!reviewPaperId || lastAppliedPaperDeepLinkRef.current !== `review:${urlPaperId}`)
    ) {
      return projectPapers.find((p) => p.id === urlPaperId) ?? projectPapers[0] ?? null;
    }
    return projectPapers.find((p) => p.id === reviewPaperId) ?? projectPapers[0] ?? null;
  }, [activeTab, projectPapers, reviewPaperId, urlPaperId]);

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
    for (const art of [...allArtifacts, ...(reviewPaperArtifactsQuery.data ?? [])]) {
      if (art.skillId === "ks.research.peer-review" || art.skillId === "ks.research.idea-spark") {
        merged.set(art.id, art);
      }
    }
    return Array.from(merged.values());
  }, [allArtifacts, reviewPaperArtifactsQuery.data]);

  const effectiveSelectedArtifactId = useMemo(() => {
    const lookup: Record<"reading" | "synthesis" | "review", readonly ArtifactSummary[]> = {
      reading: readingArtifacts,
      synthesis: synthesisArtifacts,
      review: reviewArtifacts,
    };
    if (activeTab !== "reading" && activeTab !== "synthesis" && activeTab !== "review") {
      return null;
    }
    const list = lookup[activeTab];
    if (urlArtifactId && list.some((a) => a.id === urlArtifactId)) {
      return urlArtifactId;
    }
    const chosen = selectedArtifactByTab[activeTab];
    if (chosen && list.some((a) => a.id === chosen)) return chosen;
    return list[0]?.id ?? null;
  }, [
    activeTab,
    readingArtifacts,
    reviewArtifacts,
    selectedArtifactByTab,
    synthesisArtifacts,
    urlArtifactId,
  ]);

  const artifactDetailQuery = useQuery({
    queryKey: ["artifact", effectiveSelectedArtifactId],
    queryFn: () => api.artifactGet(effectiveSelectedArtifactId!),
    enabled: Boolean(effectiveSelectedArtifactId),
  });
  const bibPreviewQuery = useQuery({
    queryKey: ["synthesisBibPreview", projectId, synthesisPaperIds, bibStyle],
    queryFn: () =>
      api.researchCitationsExport({ paperIds: synthesisPaperIds, format: bibStyle }),
    enabled: activeTab === "synthesis" && synthesisPaperIds.length > 0,
  });

  const addPaperMutation = useMutation({
    mutationFn: ({ paperId, role }: { paperId: string; role: ProjectPaperRole }) =>
      api.researchProjectAddPaper(projectId!, paperId, role),
    onMutate: () => setActionError(null),
    onSuccess: async (_res, vars) => {
      setAddLibraryPaperId("");
      setPaperRoles((prev) => ({ ...prev, [vars.paperId]: vars.role }));
      await invalidateResearchProjectMutation(qc, { projectId, membershipChanged: true });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const removePaperMutation = useMutation({
    mutationFn: (paperId: string) => api.researchProjectRemovePaper(projectId!, paperId),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await invalidateResearchProjectMutation(qc, { projectId, membershipChanged: true });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const handleIngestPaperPdf = async (paperId: string, pdfUrl: string | null) => {
    if (ingestingPaperId) return;
    setIngestingPaperId(paperId);
    setActionError(null);
    try {
      const updated = await api.researchPaperIngestPdf({ paperId, pdfUrl });
      await invalidateResearchPaperMutation(qc, {
        paperId: updated.id,
        materialId: updated.materialId,
        projectId,
        includeMaterials: true,
      });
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
            const bucket =
              req.skillId === "ks.research.compare-matrix" ||
              req.skillId === "ks.research.literature-review"
                ? "synthesis"
                : req.skillId === "ks.research.peer-review" ||
                    req.skillId === "ks.research.idea-spark"
                  ? "review"
                  : "reading";
            setSelectedArtifactByTab((prev) => ({ ...prev, [bucket]: completedId }));
          }
          void invalidateResearchTaskOutput(qc, {
            skillId: req.skillId,
            status: "completed",
            scopeKind: req.scopeKind,
            scopeId: req.scopeId,
            artifactId: ev.artifactId,
          });
        }
      });
      openDrawer(task.id);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setStartingSkill(null);
    }
  };

  const pdfReadyCount = projectPapers.filter((p) => Boolean(p.materialId)).length;
  const charterStatus = charterSummaryQuery.data?.status ?? "draft";
  const charterHasRq = Boolean(charterSummaryQuery.data?.rq?.trim());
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
  const frozenDatasetsCount = datasetSpecsSummary.filter((d) => d.status === "frozen").length;
  const awaitingTriageCount = (screeningSummaryQuery.data ?? []).filter(
    (s) => s.stage === "candidate" || s.decidedBy === "agent",
  ).length;
  const evidenceRowsCount = (evidenceSummaryQuery.data ?? []).length;
  const manuscriptSectionsCount = (manuscriptSummaryQuery.data ?? []).length;

  const stepperLiveCounts = useMemo<ResearchStepperLiveCounts>(
    () => ({
      synthesisDocsCount: synthesisArtifacts.length,
      reviewDocsCount: reviewArtifacts.length,
      awaitingTriageCount,
      evidenceRowsCount,
      frozenDatasetsCount,
      manuscriptSectionsCount,
    }),
    [
      awaitingTriageCount,
      evidenceRowsCount,
      frozenDatasetsCount,
      manuscriptSectionsCount,
      reviewArtifacts.length,
      synthesisArtifacts.length,
    ],
  );

  const handleReadingPaperIdChange = useCallback(
    (nextPaperId: string) => {
      lastAppliedPaperDeepLinkRef.current = `reading:${nextPaperId}`;
      setReadingPaperId(nextPaperId);
      setSearchParams(
        (prev) => buildResearchProjectSearchParams(prev, { tab: "reading", paperId: nextPaperId }),
        { replace: true },
      );
    },
    [setSearchParams],
  );

  const handleReviewPaperIdChange = useCallback(
    (nextPaperId: string) => {
      lastAppliedPaperDeepLinkRef.current = `review:${nextPaperId}`;
      setReviewPaperId(nextPaperId);
      setSearchParams(
        (prev) => buildResearchProjectSearchParams(prev, { tab: "review", paperId: nextPaperId }),
        { replace: true },
      );
    },
    [setSearchParams],
  );

  const stagesMeta: readonly ResearchStageMeta[] = [
    {
      id: 1,
      num: t("researchStages.stage1.num"),
      title: t("researchStages.stage1.title"),
      short: t("researchStages.stage1.short"),
      desc: t("researchStages.stage1.desc"),
      kpi: t("researchStages.kpiPapers", { total: projectPapers.length, pdfs: pdfReadyCount }),
      ctaLabel: t("researchStages.launchScoutCta"),
      status:
        projectPapers.length > 0 && pdfReadyCount > 0
          ? "completed"
          : projectPapers.length > 0
            ? "in_progress"
            : "pending",
    },
    {
      id: 2,
      num: t("researchStages.stage2.num"),
      title: t("researchStages.stage2.title"),
      short: t("researchStages.stage2.short"),
      desc: t("researchStages.stage2.desc"),
      kpi:
        charterStatus === "locked"
          ? t("researchStages.kpiCharterLocked")
          : t("researchStages.kpiCharterDraft"),
      ctaLabel: t("researchStages.launchAdvisorCta"),
      status: charterStatus === "locked" ? "completed" : charterHasRq ? "in_progress" : "pending",
    },
    {
      id: 3,
      num: t("researchStages.stage3.num"),
      title: t("researchStages.stage3.title"),
      short: t("researchStages.stage3.short"),
      desc: t("researchStages.stage3.desc"),
      kpi: t("researchStages.kpiDatasets", {
        validated: validatedDatasetsCount,
        total: datasetSpecsSummary.length,
      }),
      ctaLabel: t("researchStages.launchDatasetCta"),
      status:
        validatedDatasetsCount > 0
          ? "completed"
          : datasetSpecsSummary.length > 0
            ? "in_progress"
            : "pending",
    },
    {
      id: 4,
      num: t("researchStages.stage4.num"),
      title: t("researchStages.stage4.title"),
      short: t("researchStages.stage4.short"),
      desc: t("researchStages.stage4.desc"),
      kpi: t("researchStages.kpiFacts", {
        observed: observedFactsCount,
        plans: experimentPlansCount,
      }),
      ctaLabel: t("researchStages.launchExperimentCta"),
      status:
        observedFactsCount > 0 && experimentPlansCount > 0
          ? "completed"
          : observedFactsCount > 0 || experimentPlansCount > 0
            ? "in_progress"
            : "pending",
    },
    {
      id: 5,
      num: t("researchStages.stage5.num"),
      title: t("researchStages.stage5.title"),
      short: t("researchStages.stage5.short"),
      desc: t("researchStages.stage5.desc"),
      kpi: t("researchStages.kpiClaims", {
        supported: supportedClaimsCount,
        total: claimAuditsSummary.length,
      }),
      ctaLabel: t("researchStages.launchAuditorCta"),
      status:
        claimAuditsSummary.length > 0 && supportedClaimsCount === claimAuditsSummary.length
          ? "completed"
          : claimAuditsSummary.length > 0
            ? "in_progress"
            : "pending",
    },
  ];

  const handleStageQuickAgentLaunch = (stage: ResearchStageId) => {
    const launchers: Record<ResearchStageId, () => void> = {
      1: () => {
        setActiveTab("scout");
        setAutoRunScoutToken((n) => n + 1);
      },
      2: () => {
        setActiveTab("scout");
        setAutoRunAdvisorToken((n) => n + 1);
      },
      3: () => {
        setActiveTab("datasets");
        setAutoRunDatasetToken((n) => n + 1);
      },
      4: () => {
        setActiveTab("experiments");
        setAutoRunExperimentToken((n) => n + 1);
      },
      5: () => {
        setActiveTab("manuscript");
        setAutoRunAuditorToken((n) => n + 1);
      },
    };
    launchers[stage]();
  };

  const handleOpenExportModal = (artifact: ArtifactSummary, venue?: AcademicVenue) => {
    setExportModalVenue(venue ?? charterTargetVenue);
    setExportModalArtifact(artifact);
  };

  const handleSimulateRebuttal = (artifact: ArtifactDetail, targetReviewPaper: PaperView) => {
    const artifactPaperId = parseArtifactPaperId(artifact.metadataJson);
    const matchedPaper = artifactPaperId
      ? projectPapers.find((p) => p.id === artifactPaperId) ?? null
      : targetReviewPaper;
    openTutor(
      {
        scopeType: "paper",
        scopeId: artifactPaperId ?? targetReviewPaper.id,
        paperProjectId: projectId,
        materialId: matchedPaper?.materialId ?? artifact.summary.materialId ?? null,
        artifactId: artifact.summary.id,
        label: matchedPaper?.title ?? artifact.summary.title,
      },
      { draftPrompt: t("research.workspace.review.rebuttalPrompt") },
    );
  };

  return {
    isLoading: projectsQuery.isLoading,
    project,
    projectPapers,
    availableToAdd,
    pdfReadyCount,
    activeTab,
    activeStage,
    focusedPaperId: urlPaperId,
    stagesMeta,
    stepperLiveCounts,
    epistemicMode,
    epistemicInspectorOpen,
    epistemicQuickText,
    lastEpistemicReport,
    isValidatingEpistemic: validateEpistemicMutation.isPending,
    memoryModalOpen,
    importModalOpen,
    actionError,
    addLibraryPaperId,
    addRole,
    paperRoles,
    isAddingPaper: addPaperMutation.isPending,
    ingestingPaperId,
    readingPaper,
    readingDetail,
    readingAddons,
    readingArtifacts,
    synthesisPaperIds,
    bibStyle,
    bibPreviewContent: bibPreviewQuery.data?.content,
    synthesisAddons,
    synthesisArtifacts,
    reviewPaper,
    ideaScope,
    reviewAddons,
    reviewArtifacts,
    effectiveSelectedArtifactId,
    activeArtifactDetail: artifactDetailQuery.data,
    charterTargetVenue,
    startingSkill,
    exportModalArtifact,
    exportModalVenue,
    autoRunScoutToken,
    autoRunAdvisorToken,
    autoRunDatasetToken,
    autoRunExperimentToken,
    autoRunAuditorToken,
    setActiveTab,
    navigateToProjectTarget,
    handleSelectStage,
    setEpistemicInspectorOpen,
    setEpistemicQuickText,
    setLastEpistemicReport,
    setMemoryModalOpen,
    setImportModalOpen,
    setAddLibraryPaperId,
    setAddRole,
    setReadingPaperId: handleReadingPaperIdChange,
    setReadingDetail,
    setReadingAddons,
    setBibStyle,
    setSynthesisAddons,
    setReviewPaperId: handleReviewPaperIdChange,
    setIdeaScope,
    setReviewAddons,
    setExportModalArtifact,
    selectArtifactForTab: (tab: "reading" | "synthesis" | "review", id: string) => {
      setSelectedArtifactByTab((prev) => ({ ...prev, [tab]: id }));
      setSearchParams(
        (prev) =>
          buildResearchProjectSearchParams(prev, {
            tab,
            paperId:
              tab === "reading"
                ? readingPaper?.id ?? null
                : tab === "review"
                  ? reviewPaper?.id ?? null
                  : null,
            artifactId: id,
          }),
        { replace: true },
      );
    },
    selectAllSynthesisPapers: () =>
      setSynthesisPaperIds(projectPapers.slice(0, MAX_COMPARE_MATRIX_PAPERS).map((p) => p.id)),
    clearSynthesisPapers: () => setSynthesisPaperIds([]),
    toggleSynthesisPaper: (paperId: string) =>
      setSynthesisPaperIds((prev) =>
        prev.includes(paperId) ? prev.filter((id) => id !== paperId) : [...prev, paperId],
      ),
    consumeAutoRunScout,
    consumeAutoRunAdvisor,
    consumeAutoRunDataset,
    consumeAutoRunExperiment,
    consumeAutoRunAuditor,
    handleSwitchEpistemicMode,
    validateEpistemic: (text: string) => validateEpistemicMutation.mutate(text),
    handleStageQuickAgentLaunch,
    handleAddPaper: (paperId: string, role: ProjectPaperRole) =>
      addPaperMutation.mutate({ paperId, role }),
    handleRemovePaper: (paperId: string) => removePaperMutation.mutate(paperId),
    handleIngestPaperPdf,
    runResearchSkill,
    handleOpenExportModal,
    handleSimulateRebuttal,
  };
}
