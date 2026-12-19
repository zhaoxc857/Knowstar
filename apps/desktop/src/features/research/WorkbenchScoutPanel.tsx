import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpen,
  CheckCircle2,
  ClipboardCheck,
  Compass,
  Edit3,
  Loader2,
  Lock,
  Plus,
  Save,
  Scale,
  ShieldAlert,
  Sparkles,
  XCircle,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  WorkbenchDeepLinkScope,
  WorkbenchNoticeBanner,
  WorkbenchShortcutKbd,
  formatJsonObjectInput,
  hasAnyOpenDialogOverlay,
  useConsumeAutoRunToken,
  useWorkbenchDeepLink,
} from "@/features/research/workbenchShared";
import { useErrorText } from "@/lib/errors";
import { api, type PaperView } from "@/lib/ipc";
import {
  invalidateResearchCharterMutation,
  invalidateResearchEvidenceMutation,
  invalidateResearchScoutMutation,
  invalidateResearchTaskOutput,
} from "@/lib/researchCacheSync";
import { formatPaperByline } from "@/lib/researchFormatters";
import { isResearchShortcutBlocked } from "@/lib/researchShortcuts";
import {
  researchWorkbenchApi,
  type CharterStatus,
  type DesignAdvisorMode,
  type DesignAdvisorRunResult,
  type EpistemicMode,
  type EpistemicValidationReport,
  type PaperEvidence,
  type ResearchScreening,
  type ScreeningDecisionItem,
  type ScreeningStage,
  type WorkbenchTaskView,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

const VENUES = ["neurips", "iclr", "acl", "ieee", "generic"] as const;
const SCREENING_STAGES: readonly ScreeningStage[] = [
  "candidate",
  "ta_in",
  "ta_out",
  "ft_in",
  "ft_out",
] as const;

function stageBadgeClass(stage: ScreeningStage): string {
  switch (stage) {
    case "ft_in":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300";
    case "ta_in":
      return "border-blue-500/40 bg-blue-500/15 text-blue-700 dark:text-blue-300";
    case "ta_out":
    case "ft_out":
      return "border-rose-500/40 bg-rose-500/10 text-rose-700 dark:text-rose-300";
    default:
      return "bg-muted text-muted-foreground";
  }
}

function formatHypothesesForInput(value: unknown): string {
  if (value == null) return "";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    if (value.length === 0) return "";
    if (
      value.every((item) => typeof item === "string") &&
      !value.some((item) => {
        const t = item.trim();
        return t.startsWith("[") || t.startsWith("{");
      })
    ) {
      return value.join("\n");
    }
    return JSON.stringify(value, null, 2);
  }
  if (typeof value === "object") {
    if (Object.keys(value as Record<string, unknown>).length === 0) return "";
    return JSON.stringify(value, null, 2);
  }
  return String(value);
}

function looksLikeIntendedJsonArray(trimmed: string): boolean {
  if (/^\[\s*(?:"|\{)/.test(trimmed)) return true;
  if (/^\[[^\]]+\]\s+\S/.test(trimmed)) return false;
  if (/^\[\s*(?:null|true|false|-?\d)/.test(trimmed)) return true;
  if (!trimmed.includes("\n") && (trimmed.includes('"') || trimmed.includes("{"))) {
    return true;
  }
  return false;
}

function parseHypothesesFromInput(text: string, invalidJsonMsg: string): unknown {
  const trimmed = text.trim();
  if (!trimmed) return [];
  if (trimmed.startsWith("{")) {
    try {
      return JSON.parse(trimmed);
    } catch {
      throw new Error(invalidJsonMsg);
    }
  }
  if (trimmed.startsWith("[")) {
    try {
      return JSON.parse(trimmed);
    } catch {
      if (looksLikeIntendedJsonArray(trimmed)) {
        throw new Error(invalidJsonMsg);
      }
    }
  }
  return trimmed
    .split("\n")
    .map((s) => s.trim())
    .filter(Boolean);
}

function parseProtocolFromInput(
  text: string,
  invalidJsonMsg: string,
): Record<string, unknown> {
  const trimmed = text.trim();
  if (!trimmed) return {};
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      throw new Error(invalidJsonMsg);
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error(invalidJsonMsg);
    }
    return parsed as Record<string, unknown>;
  }
  return { notes: trimmed };
}

export interface WorkbenchScoutPanelProps {
  projectId: string;
  projectPapers: PaperView[];
  epistemicMode?: EpistemicMode;
  onEpistemicReport?: (report: EpistemicValidationReport) => void;
  autoRunScoutToken?: number;
  onConsumeAutoRunScout?: () => void;
  autoRunAdvisorToken?: number;
  onConsumeAutoRunAdvisor?: () => void;
}

export function WorkbenchScoutPanel(props: WorkbenchScoutPanelProps) {
  return (
    <WorkbenchDeepLinkScope>
      <WorkbenchScoutPanelInner {...props} />
    </WorkbenchDeepLinkScope>
  );
}

function WorkbenchScoutPanelInner({
  projectId,
  projectPapers,
  epistemicMode,
  onEpistemicReport,
  autoRunScoutToken = 0,
  onConsumeAutoRunScout,
  autoRunAdvisorToken = 0,
  onConsumeAutoRunAdvisor,
}: WorkbenchScoutPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { navigateToProjectTarget } = useWorkbenchDeepLink();

  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // Charter form state
  const [rq, setRq] = useState("");
  const [subQuestionsText, setSubQuestionsText] = useState("");
  const [scopeIn, setScopeIn] = useState("");
  const [scopeOut, setScopeOut] = useState("");
  const [inclusionCriteria, setInclusionCriteria] = useState("");
  const [exclusionCriteria, setExclusionCriteria] = useState("");
  const [hypothesesText, setHypothesesText] = useState("");
  const [protocolText, setProtocolText] = useState("");
  const [targetVenue, setTargetVenue] = useState<string>("neurips");
  const [charterStatus, setCharterStatus] = useState<CharterStatus>("draft");
  const [charterHydrated, setCharterHydrated] = useState(false);

  // Scout & PRISMA screening state
  const [scoutPrompt, setScoutPrompt] = useState("");
  const [stageFilter, setStageFilter] = useState<ScreeningStage | "all">("all");
  const [pendingDecisions, setPendingDecisions] = useState<Record<string, ScreeningStage>>({});
  const [approvalNote, setApprovalNote] = useState("");
  const [scoutSummary, setScoutSummary] = useState<string | null>(null);
  const [activeScoutTask, setActiveScoutTask] = useState<WorkbenchTaskView | null>(null);
  const [activeScreeningId, setActiveScreeningId] = useState<string | null>(null);
  const screeningRowRefs = useRef<Map<string, HTMLTableRowElement>>(new Map());

  // P2 Research Design Advisor state (Scoping | Red-Team Protocol Critic)
  const [advisorMode, setAdvisorMode] = useState<DesignAdvisorMode>("scoping");
  const [advisorQuestion, setAdvisorQuestion] = useState("");
  const [lastAdvisorRun, setLastAdvisorRun] = useState<DesignAdvisorRunResult | null>(null);

  // Evidence matrix editor state
  const [editingEvidence, setEditingEvidence] = useState<{
    id?: string | null;
    paperId: string;
    problem: string;
    method: string;
    assumptions: string;
    datasets: string;
    baselines: string;
    metrics?: unknown;
    limitations: string;
    riskOfBias: string;
    verifiedByHuman: boolean;
  } | null>(null);

  const charterQuery = useQuery({
    queryKey: ["researchCharter", projectId],
    queryFn: () => researchWorkbenchApi.charterGet(projectId),
  });

  const screeningQuery = useQuery({
    queryKey: ["researchScreening", projectId],
    queryFn: async () => (await researchWorkbenchApi.screeningList(projectId)) ?? [],
  });

  const evidenceQuery = useQuery({
    queryKey: ["researchEvidence", projectId],
    queryFn: async () => (await researchWorkbenchApi.evidenceList(projectId)) ?? [],
  });

  const projectTasksQuery = useQuery({
    queryKey: ["researchScoutTasks", projectId],
    queryFn: async () =>
      (await api.taskList({ scopeKind: "research_project", scopeId: projectId })) ?? [],
  });

  // Hydrate charter form on initial load
  useEffect(() => {
    if (charterHydrated || charterQuery.isLoading) return;
    const c = charterQuery.data;
    if (c) {
      setRq(c.rq ?? "");
      setSubQuestionsText((c.subQuestions ?? []).join("\n"));
      setScopeIn(c.scopeIn ?? "");
      setScopeOut(c.scopeOut ?? "");
      const crit = c.screeningCriteria ?? {};
      setInclusionCriteria(typeof crit.inclusion === "string" ? crit.inclusion : "");
      setExclusionCriteria(typeof crit.exclusion === "string" ? crit.exclusion : "");
      setHypothesesText(formatHypothesesForInput(c.hypotheses));
      setProtocolText(formatJsonObjectInput(c.protocol));
      setTargetVenue(c.targetVenue || "neurips");
      setCharterStatus(c.status ?? "draft");
    }
    setCharterHydrated(true);
  }, [charterHydrated, charterQuery.data, charterQuery.isLoading]);

  const awaitingTask = useMemo<WorkbenchTaskView | null>(() => {
    if (
      activeScoutTask &&
      activeScoutTask.status === "awaiting_approval" &&
      activeScoutTask.skillId === "literature-scout"
    ) {
      return activeScoutTask;
    }
    const list = (projectTasksQuery.data ?? []) as WorkbenchTaskView[];
    return (
      list.find(
        (task) =>
          task.status === "awaiting_approval" &&
          task.skillId === "literature-scout",
      ) ?? null
    );
  }, [activeScoutTask, projectTasksQuery.data]);

  const screenings = useMemo(() => screeningQuery.data ?? [], [screeningQuery.data]);
  const evidenceList = useMemo(() => evidenceQuery.data ?? [], [evidenceQuery.data]);

  const stageCounts = useMemo(() => {
    const counts: Record<ScreeningStage, number> = {
      candidate: 0,
      ta_in: 0,
      ta_out: 0,
      ft_in: 0,
      ft_out: 0,
    };
    for (const row of screenings) {
      const effectiveStage = pendingDecisions[row.id] ?? row.stage;
      counts[effectiveStage] = (counts[effectiveStage] ?? 0) + 1;
    }
    return counts;
  }, [pendingDecisions, screenings]);

  const filteredScreenings = useMemo(() => {
    if (stageFilter === "all") return screenings;
    return screenings.filter((row) => (pendingDecisions[row.id] ?? row.stage) === stageFilter);
  }, [pendingDecisions, screenings, stageFilter]);

  const paperMap = useMemo(() => {
    const map = new Map<string, PaperView>();
    for (const p of projectPapers) map.set(p.id, p);
    return map;
  }, [projectPapers]);

  const saveCharterMutation = useMutation({
    mutationFn: () => {
      const hypotheses = parseHypothesesFromInput(
        hypothesesText,
        t("researchWorkbench.scout.invalidHypothesesJson"),
      );
      const protocol = parseProtocolFromInput(
        protocolText,
        t("researchWorkbench.scout.invalidProtocolJson"),
      );
      const existingCriteria =
        charterQuery.data?.screeningCriteria &&
        typeof charterQuery.data.screeningCriteria === "object" &&
        !Array.isArray(charterQuery.data.screeningCriteria)
          ? { ...charterQuery.data.screeningCriteria }
          : {};
      if (inclusionCriteria.trim()) {
        existingCriteria.inclusion = inclusionCriteria.trim();
      } else {
        delete existingCriteria.inclusion;
      }
      if (exclusionCriteria.trim()) {
        existingCriteria.exclusion = exclusionCriteria.trim();
      } else {
        delete existingCriteria.exclusion;
      }
      return researchWorkbenchApi.charterUpsert({
        projectId,
        rq: rq.trim(),
        subQuestions: subQuestionsText
          .split("\n")
          .map((s) => s.trim())
          .filter(Boolean),
        scopeIn: scopeIn.trim(),
        scopeOut: scopeOut.trim(),
        screeningCriteria: existingCriteria,
        hypotheses,
        protocol,
        targetVenue,
        status: charterStatus,
        ...(epistemicMode ? { epistemicMode } : {}),
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async () => {
      setNotice(t("researchWorkbench.scout.charterSaved"));
      await invalidateResearchCharterMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const runScoutMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.runLiteratureScout(
        {
          projectId,
          customPrompt: scoutPrompt.trim() || null,
          ...(epistemicMode ? { epistemicMode } : {}),
          outLang: i18n.language,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (res) => {
      setActiveScoutTask(res.task);
      setScoutSummary(res.outcome.finalText || null);
      if (res.outcome.epistemicReport) {
        onEpistemicReport?.(res.outcome.epistemicReport);
      }
      setPendingDecisions({});
      setNotice(
        t("researchWorkbench.scout.scoutPausedNotice", { count: res.candidates.length }),
      );
      await invalidateResearchTaskOutput(qc, {
        skillId: "literature-scout",
        status: res.task.status,
        scopeKind: "research_project",
        scopeId: projectId,
      });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const runDesignAdvisorMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.runDesignAdvisor(
        {
          projectId,
          mode: advisorMode,
          question: advisorQuestion.trim() || null,
          ...(epistemicMode ? { epistemicMode } : {}),
          outLang: i18n.language,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (res) => {
      setLastAdvisorRun(res);
      if (res.outcome.epistemicReport) {
        onEpistemicReport?.(res.outcome.epistemicReport);
      }
      if (res.patchApplied && res.charter) {
        const c = res.charter;
        setRq(c.rq ?? "");
        setSubQuestionsText((c.subQuestions ?? []).join("\n"));
        setScopeIn(c.scopeIn ?? "");
        setScopeOut(c.scopeOut ?? "");
        const crit = c.screeningCriteria ?? {};
        setInclusionCriteria(typeof crit.inclusion === "string" ? crit.inclusion : "");
        setExclusionCriteria(typeof crit.exclusion === "string" ? crit.exclusion : "");
        setHypothesesText(formatHypothesesForInput(c.hypotheses));
        setProtocolText(formatJsonObjectInput(c.protocol));
        setTargetVenue(c.targetVenue || "neurips");
        setCharterStatus(c.status ?? "draft");
        setNotice(t("p2Research.designAdvisor.appliedNotice", { mode: res.mode }));
      } else if (res.charterLocked) {
        setNotice(t("p2Research.designAdvisor.lockedNotice", { mode: res.mode }));
      } else {
        setNotice(t("p2Research.designAdvisor.completedNotice", { mode: res.mode }));
      }
      await invalidateResearchTaskOutput(qc, {
        skillId: "research-design-advisor",
        status: "completed",
        scopeKind: "research_project",
        scopeId: projectId,
      });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  useConsumeAutoRunToken(
    autoRunScoutToken,
    onConsumeAutoRunScout,
    !runScoutMutation.isPending,
    () => runScoutMutation.mutate(),
  );

  useConsumeAutoRunToken(
    autoRunAdvisorToken,
    onConsumeAutoRunAdvisor,
    !runDesignAdvisorMutation.isPending,
    () => runDesignAdvisorMutation.mutate(),
  );

  const decideSingleMutation = useMutation({
    mutationFn: (decisions: ScreeningDecisionItem[]) =>
      researchWorkbenchApi.screeningDecide(projectId, decisions),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await invalidateResearchScoutMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const approveCheckpointMutation = useMutation({
    mutationFn: async () => {
      if (!awaitingTask) throw new Error("No checkpoint awaiting approval");
      const decisionMap = new Map<string, ScreeningDecisionItem>();
      // Include explicit pending human overrides first
      for (const [screeningId, stage] of Object.entries(pendingDecisions)) {
        decisionMap.set(screeningId, { screeningId, stage, decidedBy: "human" });
      }
      // Also confirm any agent-proposed rows while preserving untouched "candidate" stages
      for (const row of screenings) {
        if (!decisionMap.has(row.id) && row.decidedBy === "agent") {
          decisionMap.set(row.id, {
            screeningId: row.id,
            stage: row.stage,
            decidedBy: "human",
          });
        }
      }
      return researchWorkbenchApi.approveScoutCheckpoint(
        {
          taskId: awaitingTask.id,
          projectId,
          decisions: Array.from(decisionMap.values()),
          note: approvalNote.trim() || null,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (res) => {
      setActiveScoutTask(res.task);
      setPendingDecisions({});
      setApprovalNote("");
      setNotice(
        t("researchWorkbench.scout.checkpointApprovedNotice", {
          count: res.updatedScreenings.length,
          seeded: res.seededEvidence.length,
        }),
      );
      await invalidateResearchScoutMutation(qc, projectId, { checkpointApproved: true });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const cancelCheckpointMutation = useMutation({
    mutationFn: async () => {
      if (!awaitingTask) throw new Error("No checkpoint awaiting approval");
      return api.taskCancel(awaitingTask.id);
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (cancelled) => {
      setActiveScoutTask(cancelled as WorkbenchTaskView);
      setPendingDecisions({});
      setApprovalNote("");
      setNotice(t("researchWorkbench.scout.checkpointCancelledNotice"));
      await invalidateResearchScoutMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const saveEvidenceMutation = useMutation({
    mutationFn: (payload: NonNullable<typeof editingEvidence>) =>
      researchWorkbenchApi.evidenceUpsert({
        ...(payload.id ? { id: payload.id } : {}),
        projectId,
        paperId: payload.paperId,
        problem: payload.problem.trim() || null,
        method: payload.method.trim() || null,
        assumptions: payload.assumptions.trim() || null,
        datasets: payload.datasets.trim() || null,
        baselines: payload.baselines.trim() || null,
        ...(payload.metrics !== undefined ? { metrics: payload.metrics } : {}),
        limitations: payload.limitations.trim() || null,
        riskOfBias: payload.riskOfBias.trim() || null,
        verifiedByHuman: payload.verifiedByHuman,
      }),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setEditingEvidence(null);
      await invalidateResearchEvidenceMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const handleScreeningStageClick = useCallback(
    (row: ResearchScreening, stage: ScreeningStage) => {
      setActiveScreeningId(row.id);
      if (awaitingTask) {
        setPendingDecisions((prev) => ({ ...prev, [row.id]: stage }));
      } else {
        decideSingleMutation.mutate([
          { screeningId: row.id, stage, decidedBy: "human" },
        ]);
      }
    },
    [awaitingTask, decideSingleMutation],
  );

  const effectiveActiveScreeningId = useMemo(() => {
    if (filteredScreenings.length === 0) return null;
    if (activeScreeningId && filteredScreenings.some((r) => r.id === activeScreeningId)) {
      return activeScreeningId;
    }
    return filteredScreenings[0].id;
  }, [activeScreeningId, filteredScreenings]);

  const isDecisionBusy =
    decideSingleMutation.isPending ||
    approveCheckpointMutation.isPending ||
    cancelCheckpointMutation.isPending ||
    runScoutMutation.isPending;

  useEffect(() => {
    if (filteredScreenings.length === 0) return;

    const onKeyDown = (event: KeyboardEvent) => {
      if (
        isResearchShortcutBlocked(event) ||
        hasAnyOpenDialogOverlay() ||
        isDecisionBusy
      ) {
        return;
      }

      const currentIdx = Math.max(
        0,
        filteredScreenings.findIndex((r) => r.id === effectiveActiveScreeningId),
      );
      const currentRow = filteredScreenings[currentIdx];
      if (!currentRow) return;

      const key = event.key;
      const lower = key.toLowerCase();

      if (key === "ArrowDown" || lower === "j") {
        event.preventDefault();
        const nextRow =
          filteredScreenings[Math.min(currentIdx + 1, filteredScreenings.length - 1)];
        if (nextRow) {
          setActiveScreeningId(nextRow.id);
          const rowEl = screeningRowRefs.current.get(nextRow.id);
          if (rowEl && typeof rowEl.scrollIntoView === "function") {
            rowEl.scrollIntoView({ block: "nearest" });
          }
        }
        return;
      }

      if (key === "ArrowUp" || lower === "k") {
        event.preventDefault();
        const prevRow = filteredScreenings[Math.max(currentIdx - 1, 0)];
        if (prevRow) {
          setActiveScreeningId(prevRow.id);
          const rowEl = screeningRowRefs.current.get(prevRow.id);
          if (rowEl && typeof rowEl.scrollIntoView === "function") {
            rowEl.scrollIntoView({ block: "nearest" });
          }
        }
        return;
      }

      if (key === "1" || lower === "i") {
        event.preventDefault();
        handleScreeningStageClick(currentRow, "ta_in");
        return;
      }
      if (key === "2" || lower === "e") {
        event.preventDefault();
        handleScreeningStageClick(currentRow, "ta_out");
        return;
      }
      if (key === "3" || lower === "f") {
        event.preventDefault();
        handleScreeningStageClick(currentRow, "ft_in");
        return;
      }
      if (key === "4" || lower === "x") {
        event.preventDefault();
        handleScreeningStageClick(currentRow, "ft_out");
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    effectiveActiveScreeningId,
    filteredScreenings,
    handleScreeningStageClick,
    isDecisionBusy,
  ]);

  const openEvidenceEditor = (paperId: string, existing?: PaperEvidence) => {
    setEditingEvidence({
      id: existing?.id ?? null,
      paperId,
      problem: existing?.problem ?? "",
      method: existing?.method ?? "",
      assumptions: existing?.assumptions ?? "",
      datasets: existing?.datasets ?? "",
      baselines: existing?.baselines ?? "",
      metrics: existing?.metrics,
      limitations: existing?.limitations ?? "",
      riskOfBias: existing?.riskOfBias ?? "",
      verifiedByHuman: existing?.verifiedByHuman ?? true,
    });
  };

  const unmappedPapers = useMemo(() => {
    const mapped = new Set(evidenceList.map((e) => e.paperId));
    return projectPapers.filter((p) => !mapped.has(p.id));
  }, [evidenceList, projectPapers]);

  return (
    <div className="space-y-5" data-testid="workbench-scout-panel">
      <WorkbenchNoticeBanner
        error={actionError}
        notice={notice}
        errorTestId="scout-error-banner"
        noticeTestId="scout-status-notice"
      />

      {/* 1. Research Charter Editor */}
      <Card data-testid="charter-card">
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
          <div>
            <CardTitle className="flex items-center gap-2 text-base">
              <Compass className="size-4 text-primary" />
              {t("researchWorkbench.scout.charterTitle")}
            </CardTitle>
            <CardDescription className="text-xs">
              {t("researchWorkbench.scout.charterDesc")}
            </CardDescription>
          </div>
          <div className="flex items-center gap-2">
            <Select
              aria-label={t("researchWorkbench.scout.targetVenue")}
              data-testid="charter-venue-select"
              value={targetVenue}
              onChange={(e) => setTargetVenue(e.target.value)}
              className="h-8 w-32 text-xs"
            >
              {VENUES.map((v) => (
                <option key={v} value={v}>
                  {v.toUpperCase()}
                </option>
              ))}
            </Select>
            <Select
              aria-label={t("researchWorkbench.scout.charterStatus")}
              data-testid="charter-status-select"
              value={charterStatus}
              onChange={(e) => setCharterStatus(e.target.value as CharterStatus)}
              className="h-8 w-28 text-xs"
            >
              <option value="draft">{t("researchWorkbench.scout.statusDraft")}</option>
              <option value="locked">{t("researchWorkbench.scout.statusLocked")}</option>
            </Select>
            <Button
              type="button"
              size="sm"
              data-testid="charter-save-btn"
              disabled={saveCharterMutation.isPending}
              onClick={() => saveCharterMutation.mutate()}
            >
              {saveCharterMutation.isPending ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <Save className="size-3.5" />
              )}
              {t("researchWorkbench.scout.saveCharter")}
            </Button>
          </div>
        </CardHeader>
        <CardContent className="grid gap-3 md:grid-cols-2">
          <div className="space-y-1 md:col-span-2">
            <Label htmlFor="charter-rq" className="text-xs">
              {t("researchWorkbench.scout.rqLabel")}
            </Label>
            <Input
              id="charter-rq"
              data-testid="charter-rq-input"
              value={rq}
              onChange={(e) => setRq(e.target.value)}
              placeholder={t("researchWorkbench.scout.rqPlaceholder")}
              className="text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="charter-scope-in" className="text-xs">
              {t("researchWorkbench.scout.inclusionLabel")}
            </Label>
            <Textarea
              id="charter-scope-in"
              data-testid="charter-inclusion-input"
              rows={2}
              value={inclusionCriteria}
              onChange={(e) => setInclusionCriteria(e.target.value)}
              placeholder={t("researchWorkbench.scout.inclusionPlaceholder")}
              className="text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="charter-scope-out" className="text-xs">
              {t("researchWorkbench.scout.exclusionLabel")}
            </Label>
            <Textarea
              id="charter-scope-out"
              data-testid="charter-exclusion-input"
              rows={2}
              value={exclusionCriteria}
              onChange={(e) => setExclusionCriteria(e.target.value)}
              placeholder={t("researchWorkbench.scout.exclusionPlaceholder")}
              className="text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="charter-subq" className="text-xs">
              {t("researchWorkbench.scout.subQuestionsLabel")}
            </Label>
            <Textarea
              id="charter-subq"
              rows={2}
              value={subQuestionsText}
              onChange={(e) => setSubQuestionsText(e.target.value)}
              placeholder={t("researchWorkbench.scout.subQuestionsPlaceholder")}
              className="text-xs"
            />
          </div>
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <Label htmlFor="charter-in" className="text-xs">
                {t("researchWorkbench.scout.scopeInLabel")}
              </Label>
              <Textarea
                id="charter-in"
                rows={2}
                value={scopeIn}
                onChange={(e) => setScopeIn(e.target.value)}
                className="text-xs"
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="charter-out" className="text-xs">
                {t("researchWorkbench.scout.scopeOutLabel")}
              </Label>
              <Textarea
                id="charter-out"
                rows={2}
                value={scopeOut}
                onChange={(e) => setScopeOut(e.target.value)}
                className="text-xs"
              />
            </div>
          </div>
          <div className="space-y-1">
            <Label htmlFor="charter-hypotheses" className="text-xs">
              {t("researchWorkbench.scout.hypothesesLabel")}
            </Label>
            <Textarea
              id="charter-hypotheses"
              data-testid="charter-hypotheses-input"
              rows={3}
              value={hypothesesText}
              onChange={(e) => setHypothesesText(e.target.value)}
              placeholder={t("researchWorkbench.scout.hypothesesPlaceholder")}
              className="font-mono text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="charter-protocol" className="text-xs">
              {t("researchWorkbench.scout.protocolLabel")}
            </Label>
            <Textarea
              id="charter-protocol"
              data-testid="charter-protocol-input"
              rows={3}
              value={protocolText}
              onChange={(e) => setProtocolText(e.target.value)}
              placeholder={t("researchWorkbench.scout.protocolPlaceholder")}
              className="font-mono text-xs"
            />
          </div>
        </CardContent>
      </Card>

      {/* 1b. P2 Research Design Advisor (Socratic RQ Scoping & Red-Team Protocol Critic) */}
      <Card data-testid="design-advisor-card">
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
          <div>
            <CardTitle className="flex items-center gap-2 text-base">
              <Scale className="size-4 text-primary" />
              {t("p2Research.designAdvisor.title")}
            </CardTitle>
            <CardDescription className="text-xs">
              {t("p2Research.designAdvisor.desc")}
            </CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button
              type="button"
              size="sm"
              variant={advisorMode === "scoping" ? "default" : "outline"}
              data-testid="advisor-mode-scoping"
              onClick={() => setAdvisorMode("scoping")}
              className="h-7 px-2.5 text-xs"
            >
              {t("p2Research.designAdvisor.modeScoping")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant={advisorMode === "red_team" ? "destructive" : "outline"}
              data-testid="advisor-mode-red-team"
              onClick={() => setAdvisorMode("red_team")}
              className="h-7 px-2.5 text-xs"
            >
              <ShieldAlert className="size-3.5" />
              {t("p2Research.designAdvisor.modeRedTeam")}
            </Button>
          </div>
        </CardHeader>
        <CardContent className="space-y-3 text-xs">
          <div className="flex flex-wrap items-start gap-2">
            <Textarea
              data-testid="advisor-question-input"
              rows={2}
              value={advisorQuestion}
              onChange={(e) => setAdvisorQuestion(e.target.value)}
              placeholder={t("p2Research.designAdvisor.promptPlaceholder")}
              className="min-w-[260px] flex-1 text-xs"
            />
            <Button
              type="button"
              size="sm"
              data-testid="run-design-advisor-btn"
              disabled={runDesignAdvisorMutation.isPending}
              onClick={() => runDesignAdvisorMutation.mutate()}
              className="shrink-0"
            >
              {runDesignAdvisorMutation.isPending ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <Scale className="size-3.5" />
              )}
              {runDesignAdvisorMutation.isPending
                ? t("p2Research.designAdvisor.running")
                : t("p2Research.designAdvisor.runBtn")}
            </Button>
          </div>

          {lastAdvisorRun && (
            <div
              data-testid="design-advisor-result"
              className="space-y-2.5 rounded-lg border border-border bg-muted/20 p-3"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold text-foreground">
                  {t("p2Research.designAdvisor.critiqueTitle")}
                </span>
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge data-testid="advisor-role-badge" className="bg-muted text-[10px]">
                    {t("p2Research.designAdvisor.roleBadge", { role: lastAdvisorRun.roleUsed })}
                  </Badge>
                  {lastAdvisorRun.patchApplied ? (
                    <Badge
                      data-testid="advisor-patch-status-badge"
                      className="border-emerald-500/40 bg-emerald-500/15 text-[10px] text-emerald-700 dark:text-emerald-300"
                    >
                      <CheckCircle2 className="mr-1 size-3" />
                      {t("p2Research.designAdvisor.patchAppliedBadge")}
                    </Badge>
                  ) : lastAdvisorRun.charterLocked ? (
                    <Badge
                      data-testid="advisor-patch-status-badge"
                      className="border-amber-500/40 bg-amber-500/15 text-[10px] text-amber-800 dark:text-amber-200"
                    >
                      <Lock className="mr-1 size-3" />
                      {t("p2Research.designAdvisor.charterLockedBadge")}
                    </Badge>
                  ) : (
                    <Badge
                      data-testid="advisor-patch-status-badge"
                      className="bg-muted text-[10px] text-muted-foreground"
                    >
                      {t("p2Research.designAdvisor.noPatchBadge")}
                    </Badge>
                  )}
                </div>
              </div>
              {lastAdvisorRun.outcome.finalText && (
                <div data-testid="advisor-critique-text" className="text-xs text-foreground">
                  <DocRenderer
                    content={
                      lastAdvisorRun.outcome.epistemicReport?.sanitizedText?.trim() ||
                      lastAdvisorRun.outcome.finalText
                    }
                    autoResolveCitations={false}
                  />
                </div>
              )}
              {lastAdvisorRun.proposedPatch != null && (
                <div className="space-y-1">
                  <div className="text-[11px] font-medium text-muted-foreground">
                    {t("p2Research.designAdvisor.proposedPatchTitle")}
                  </div>
                  <pre
                    data-testid="advisor-proposed-patch"
                    className="ks-glass-field max-h-48 overflow-auto rounded-lg border border-border/60 p-2 font-mono text-[11px] text-foreground"
                  >
                    {JSON.stringify(lastAdvisorRun.proposedPatch, null, 2)}
                  </pre>
                </div>
              )}
            </div>
          )}
        </CardContent>
      </Card>

      {/* 2. Literature Scout & HITL PRISMA Screening */}
      <Card data-testid="prisma-screening-card">
        <CardHeader className="space-y-3 pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="flex items-center gap-2 text-base">
                <Sparkles className="size-4 text-primary" />
                {t("researchWorkbench.scout.prismaTitle")}
              </CardTitle>
              <CardDescription className="text-xs">
                {t("researchWorkbench.scout.prismaDesc")}
              </CardDescription>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Input
                data-testid="scout-custom-prompt-input"
                value={scoutPrompt}
                onChange={(e) => setScoutPrompt(e.target.value)}
                placeholder={t("researchWorkbench.scout.scoutPromptPlaceholder")}
                className="h-8 w-64 text-xs"
              />
              <Button
                type="button"
                size="sm"
                data-testid="run-literature-scout-btn"
                disabled={runScoutMutation.isPending}
                onClick={() => runScoutMutation.mutate()}
              >
                {runScoutMutation.isPending ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <Sparkles className="size-3.5" />
                )}
                {t("researchWorkbench.scout.runScoutBtn")}
              </Button>
            </div>
          </div>

          {/* HITL PRISMA Approval Banner */}
          {awaitingTask && (
            <div
              data-testid="scout-hitl-banner"
              className="space-y-2.5 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3.5 text-xs"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 font-semibold text-amber-800 dark:text-amber-200">
                  <ShieldAlert className="size-4 shrink-0" />
                  <span>{t("researchWorkbench.scout.hitlBannerTitle")}</span>
                  <Badge className="border-amber-500/40 bg-amber-500/20 text-[10px] text-amber-800 dark:text-amber-200">
                    {t("researchWorkbench.scout.awaitingApprovalBadge")}
                  </Badge>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Input
                    data-testid="scout-approval-note-input"
                    value={approvalNote}
                    onChange={(e) => setApprovalNote(e.target.value)}
                    placeholder={t("researchWorkbench.scout.approvalNotePlaceholder")}
                    className="ks-glass-field h-8 w-52 text-xs"
                  />
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="scout-cancel-checkpoint-btn"
                    disabled={
                      cancelCheckpointMutation.isPending || approveCheckpointMutation.isPending
                    }
                    onClick={() => cancelCheckpointMutation.mutate()}
                  >
                    {cancelCheckpointMutation.isPending ? (
                      <Loader2 className="size-3.5 animate-spin" />
                    ) : (
                      <XCircle className="size-3.5" />
                    )}
                    {t("researchWorkbench.scout.cancelCheckpointBtn")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-testid="scout-approve-checkpoint-btn"
                    disabled={
                      approveCheckpointMutation.isPending || cancelCheckpointMutation.isPending
                    }
                    onClick={() => approveCheckpointMutation.mutate()}
                  >
                    {approveCheckpointMutation.isPending ? (
                      <Loader2 className="size-3.5 animate-spin" />
                    ) : (
                      <ClipboardCheck className="size-3.5" />
                    )}
                    {t("researchWorkbench.scout.approvePrismaBtn")}
                  </Button>
                </div>
              </div>
              {scoutSummary && (
                <div data-testid="scout-summary-report" className="text-xs text-foreground">
                  <DocRenderer content={scoutSummary} autoResolveCitations={false} />
                </div>
              )}
            </div>
          )}

          {!awaitingTask && scoutSummary && (
            <div
              data-testid="scout-summary-report"
              className="ks-glass-surface rounded-lg border border-[var(--ks-glass-border)] p-3 text-xs text-foreground"
            >
              <DocRenderer content={scoutSummary} autoResolveCitations={false} />
            </div>
          )}

          {/* PRISMA Stage Filter Pills & Keyboard Triage Legend */}
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => setStageFilter("all")}
                className={cn(
                  "rounded-full border px-2.5 py-0.5 font-medium transition-colors",
                  stageFilter === "all"
                    ? "border-primary bg-primary/10 text-primary"
                    : "border-border text-muted-foreground hover:text-foreground",
                )}
              >
                {t("researchWorkbench.scout.filterAll")} ({screenings.length})
              </button>
              {SCREENING_STAGES.map((st) => (
                <button
                  key={st}
                  type="button"
                  onClick={() => setStageFilter(st)}
                  className={cn(
                    "rounded-full border px-2.5 py-0.5 font-medium transition-colors",
                    stageFilter === st
                      ? "border-primary bg-primary/10 text-primary"
                      : "border-border text-muted-foreground hover:text-foreground",
                  )}
                >
                  {t(`researchWorkbench.scout.stages.${st}`)} ({stageCounts[st]})
                </button>
              ))}
            </div>

            {screenings.length > 0 && (
              <div
                data-testid="scout-shortcut-legend"
                className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground"
              >
                <span className="font-medium">{t("researchFlow.shortcuts.scoutLegendLabel")}:</span>
                <WorkbenchShortcutKbd label={t("researchFlow.shortcuts.scoutNavigate")} />
                <WorkbenchShortcutKbd label={t("researchFlow.shortcuts.scoutTaIn")} />
                <WorkbenchShortcutKbd label={t("researchFlow.shortcuts.scoutTaOut")} />
                <WorkbenchShortcutKbd label={t("researchFlow.shortcuts.scoutFtIn")} />
                <WorkbenchShortcutKbd label={t("researchFlow.shortcuts.scoutFtOut")} />
              </div>
            )}
          </div>
        </CardHeader>
        <CardContent>
          {filteredScreenings.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              {t("researchWorkbench.scout.noScreeningCandidates")}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs" data-testid="screening-table">
                <thead>
                  <tr className="border-b border-border text-muted-foreground">
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.scout.colPaper")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.scout.colProvenance")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.scout.colStage")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.scout.colReason")}
                    </th>
                    <th className="py-2 text-right font-medium">
                      {t("researchWorkbench.scout.colActions")}
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {filteredScreenings.map((row) => {
                    const effectiveStage = pendingDecisions[row.id] ?? row.stage;
                    const isModified = Boolean(pendingDecisions[row.id]);
                    const isActiveRow = effectiveActiveScreeningId === row.id;
                    const isIncludedWithPaper =
                      Boolean(row.paperId) &&
                      (effectiveStage === "ta_in" || effectiveStage === "ft_in");
                    const byline = formatPaperByline(
                      { authors: row.authors, venue: row.venue, year: row.year },
                      3,
                    );
                    return (
                      <tr
                        key={row.id}
                        ref={(el) => {
                          if (el) {
                            screeningRowRefs.current.set(row.id, el);
                          } else {
                            screeningRowRefs.current.delete(row.id);
                          }
                        }}
                        data-testid={`screening-row-${row.id}`}
                        data-active-screening={isActiveRow ? "true" : "false"}
                        onClick={() => setActiveScreeningId(row.id)}
                        className={cn(
                          "transition-colors",
                          isActiveRow && "bg-primary/5 ring-1 ring-inset ring-primary/40",
                        )}
                      >
                        <td className="py-2.5 pr-3 align-top">
                          <div className="font-medium text-foreground">{row.title}</div>
                          {byline && (
                            <div className="text-[11px] text-muted-foreground">{byline}</div>
                          )}
                        </td>
                        <td className="py-2.5 pr-3 align-top">
                          {row.queryProvenance ? (
                            <Badge className="bg-muted text-[10px] font-normal">
                              {row.queryProvenance}
                            </Badge>
                          ) : (
                            <span className="text-muted-foreground">—</span>
                          )}
                        </td>
                        <td className="py-2.5 pr-3 align-top">
                          <div className="flex flex-wrap items-center gap-1">
                            <Badge className={cn("text-[10px]", stageBadgeClass(effectiveStage))}>
                              {t(`researchWorkbench.scout.stages.${effectiveStage}`)}
                            </Badge>
                            <Badge className="bg-muted/60 text-[10px] text-muted-foreground">
                              {isModified ? "human*" : row.decidedBy}
                            </Badge>
                          </div>
                        </td>
                        <td className="max-w-xs py-2.5 pr-3 align-top text-[11px] text-muted-foreground">
                          {row.reason ?? "—"}
                        </td>
                        <td className="py-2.5 text-right align-top">
                          <div className="inline-flex flex-wrap justify-end gap-1">
                            {isIncludedWithPaper && row.paperId && (
                              <Button
                                type="button"
                                size="sm"
                                variant="ghost"
                                className="h-6 px-2 text-[11px]"
                                data-testid={`screening-deep-read-${row.id}`}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  navigateToProjectTarget({
                                    tab: "reading",
                                    paperId: row.paperId,
                                  });
                                }}
                              >
                                <BookOpen className="size-3" />
                                {t("researchFlow.handoffs.deepReadInProject")}
                              </Button>
                            )}
                            <Button
                              type="button"
                              size="sm"
                              variant={effectiveStage === "ta_in" ? "default" : "outline"}
                              className="h-6 px-2 text-[11px]"
                              data-testid={`screening-ta-in-${row.id}`}
                              onClick={(e) => {
                                e.stopPropagation();
                                handleScreeningStageClick(row, "ta_in");
                              }}
                            >
                              <CheckCircle2 className="size-3" />
                              TA In
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant={effectiveStage === "ta_out" ? "destructive" : "outline"}
                              className="h-6 px-2 text-[11px]"
                              data-testid={`screening-ta-out-${row.id}`}
                              onClick={(e) => {
                                e.stopPropagation();
                                handleScreeningStageClick(row, "ta_out");
                              }}
                            >
                              <XCircle className="size-3" />
                              TA Out
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant={effectiveStage === "ft_in" ? "default" : "outline"}
                              className="h-6 px-2 text-[11px]"
                              data-testid={`screening-ft-in-${row.id}`}
                              onClick={(e) => {
                                e.stopPropagation();
                                handleScreeningStageClick(row, "ft_in");
                              }}
                            >
                              FT In
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant={effectiveStage === "ft_out" ? "destructive" : "outline"}
                              className="h-6 px-2 text-[11px]"
                              data-testid={`screening-ft-out-${row.id}`}
                              onClick={(e) => {
                                e.stopPropagation();
                                handleScreeningStageClick(row, "ft_out");
                              }}
                            >
                              FT Out
                            </Button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </CardContent>
      </Card>

      {/* 3. Structured Evidence Matrix */}
      <Card data-testid="evidence-matrix-card">
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
          <div>
            <CardTitle className="text-base">
              {t("researchWorkbench.scout.evidenceTitle")}
            </CardTitle>
            <CardDescription className="text-xs">
              {t("researchWorkbench.scout.evidenceDesc")}
            </CardDescription>
          </div>
          {unmappedPapers.length > 0 && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="evidence-add-btn"
              onClick={() => openEvidenceEditor(unmappedPapers[0].id)}
            >
              <Plus className="size-3.5" />
              {t("researchWorkbench.scout.addEvidenceBtn")}
            </Button>
          )}
        </CardHeader>
        <CardContent className="space-y-4">
          {editingEvidence && (
            <div
              data-testid="evidence-editor-form"
              className="space-y-3 rounded-lg border border-border bg-muted/20 p-3.5 text-xs"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label className="text-xs font-semibold">
                  {t("researchWorkbench.scout.editingEvidenceFor")}:{" "}
                  {paperMap.get(editingEvidence.paperId)?.title ?? editingEvidence.paperId}
                </Label>
                {unmappedPapers.length > 0 && !evidenceList.some((e) => e.paperId === editingEvidence.paperId) && (
                  <Select
                    value={editingEvidence.paperId}
                    onChange={(e) =>
                      setEditingEvidence((prev) =>
                        prev ? { ...prev, paperId: e.target.value } : null,
                      )
                    }
                    className="h-7 w-64 text-xs"
                  >
                    {unmappedPapers.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.title}
                      </option>
                    ))}
                  </Select>
                )}
              </div>
              <div className="grid gap-2 md:grid-cols-2">
                <Input
                  data-testid="evidence-problem-input"
                  value={editingEvidence.problem}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, problem: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colProblem")}
                  className="h-8 text-xs"
                />
                <Input
                  data-testid="evidence-method-input"
                  value={editingEvidence.method}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, method: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colMethod")}
                  className="h-8 text-xs"
                />
                <Input
                  data-testid="evidence-assumptions-input"
                  value={editingEvidence.assumptions}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, assumptions: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colAssumptions", {
                    defaultValue: i18n.language.startsWith("zh")
                      ? "核心假设 (Assumptions)"
                      : "Assumptions",
                  })}
                  className="h-8 text-xs md:col-span-2"
                />
                <Input
                  data-testid="evidence-datasets-input"
                  value={editingEvidence.datasets}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, datasets: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colDatasets")}
                  className="h-8 text-xs"
                />
                <Input
                  data-testid="evidence-baselines-input"
                  value={editingEvidence.baselines}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, baselines: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colBaselines")}
                  className="h-8 text-xs"
                />
                <Input
                  data-testid="evidence-limitations-input"
                  value={editingEvidence.limitations}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, limitations: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colLimitations")}
                  className="h-8 text-xs"
                />
                <Input
                  data-testid="evidence-risk-input"
                  value={editingEvidence.riskOfBias}
                  onChange={(e) =>
                    setEditingEvidence((p) => (p ? { ...p, riskOfBias: e.target.value } : null))
                  }
                  placeholder={t("researchWorkbench.scout.colRiskOfBias")}
                  className="h-8 text-xs"
                />
              </div>
              <div className="flex items-center justify-between gap-2">
                <label className="inline-flex items-center gap-1.5 text-xs">
                  <input
                    type="checkbox"
                    checked={editingEvidence.verifiedByHuman}
                    onChange={(e) =>
                      setEditingEvidence((p) =>
                        p ? { ...p, verifiedByHuman: e.target.checked } : null,
                      )
                    }
                  />
                  {t("researchWorkbench.scout.verifiedByHuman")}
                </label>
                <div className="flex gap-2">
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => setEditingEvidence(null)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-testid="evidence-save-btn"
                    disabled={saveEvidenceMutation.isPending}
                    onClick={() => saveEvidenceMutation.mutate(editingEvidence)}
                  >
                    {t("common.save")}
                  </Button>
                </div>
              </div>
            </div>
          )}

          {evidenceList.length === 0 ? (
            <p className="py-4 text-center text-xs text-muted-foreground">
              {t("researchWorkbench.scout.noEvidenceRows")}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs" data-testid="evidence-matrix-table">
                <thead>
                  <tr className="border-b border-border text-muted-foreground">
                    <th className="py-2 pr-3 font-medium">{t("researchWorkbench.scout.colPaper")}</th>
                    <th className="py-2 pr-3 font-medium">{t("researchWorkbench.scout.colProblem")}</th>
                    <th className="py-2 pr-3 font-medium">{t("researchWorkbench.scout.colMethod")}</th>
                    <th className="py-2 pr-3 font-medium">{t("researchWorkbench.scout.colDatasets")}</th>
                    <th className="py-2 pr-3 font-medium">{t("researchWorkbench.scout.colLimitations")}</th>
                    <th className="py-2 text-right font-medium">{t("researchWorkbench.scout.colActions")}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {evidenceList.map((ev) => {
                    const paper = paperMap.get(ev.paperId);
                    return (
                      <tr key={ev.id} data-testid={`evidence-row-${ev.paperId}`}>
                        <td className="py-2 pr-3 align-top font-medium">
                          <div>{paper?.title ?? ev.paperId}</div>
                          {ev.verifiedByHuman && (
                            <Badge className="mt-1 border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                              {t("researchWorkbench.scout.verifiedBadge")}
                            </Badge>
                          )}
                        </td>
                        <td className="py-2 pr-3 align-top text-muted-foreground">
                          {ev.problem ?? "—"}
                        </td>
                        <td className="py-2 pr-3 align-top text-muted-foreground">
                          {ev.method ?? "—"}
                        </td>
                        <td className="py-2 pr-3 align-top text-muted-foreground">
                          {ev.datasets ?? "—"}
                        </td>
                        <td className="py-2 pr-3 align-top text-muted-foreground">
                          {ev.limitations ?? "—"}
                        </td>
                        <td className="py-2 text-right align-top">
                          <div className="inline-flex flex-wrap items-center justify-end gap-1">
                            {ev.paperId && (
                              <>
                                <Button
                                  type="button"
                                  size="sm"
                                  variant="ghost"
                                  data-testid={`evidence-deep-read-${ev.paperId}`}
                                  className="h-7 px-2 text-xs"
                                  onClick={() =>
                                    navigateToProjectTarget({
                                      tab: "reading",
                                      paperId: ev.paperId,
                                    })
                                  }
                                >
                                  <BookOpen className="size-3.5" />
                                  {t("researchFlow.handoffs.deepReadInProject")}
                                </Button>
                                <Button
                                  type="button"
                                  size="sm"
                                  variant="ghost"
                                  data-testid={`evidence-papers-pool-${ev.paperId}`}
                                  className="h-7 px-2 text-xs"
                                  onClick={() =>
                                    navigateToProjectTarget({
                                      tab: "papers",
                                      paperId: ev.paperId,
                                    })
                                  }
                                >
                                  {t("researchFlow.handoffs.viewInPapersPool")}
                                </Button>
                              </>
                            )}
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              data-testid={`evidence-edit-${ev.paperId}`}
                              className="h-7 px-2 text-xs"
                              onClick={() => openEvidenceEditor(ev.paperId, ev)}
                            >
                              <Edit3 className="size-3.5" />
                            </Button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
