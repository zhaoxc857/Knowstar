import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  FileCode2,
  FileText,
  Info,
  Loader2,
  Lock,
  PenTool,
  Plus,
  Save,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  XCircle,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  WorkbenchDeepLinkScope,
  WorkbenchNoticeBanner,
  WorkbenchShortcutKbd,
  extractReferencedFactCodes,
  hasAnyOpenDialogOverlay,
  useConsumeAutoRunToken,
  useWorkbenchDeepLink,
} from "@/features/research/workbenchShared";
import { useErrorText } from "@/lib/errors";
import type { AcademicVenue, ArtifactSummary } from "@/lib/ipc";
import {
  invalidateResearchManuscriptCompileMutation,
  invalidateResearchManuscriptPolishMutation,
  invalidateResearchManuscriptSectionMutation,
  invalidateResearchTaskOutput,
} from "@/lib/researchCacheSync";
import { isModKey, isResearchShortcutBlocked } from "@/lib/researchShortcuts";
import {
  normalizeAcademicVenue,
  researchWorkbenchApi,
  type ClaimAudit,
  type ClaimAuditStatus,
  type ClaimAuditorRunResult,
  type EpistemicMode,
  type EpistemicValidationReport,
  type LintSeverity,
  type ManuscriptDrafterRunResult,
  type ManuscriptLintReport,
  type ManuscriptSection,
  type ManuscriptSectionStatus,
  type PolishManuscriptSectionResult,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

const SECTION_STATUSES: readonly ManuscriptSectionStatus[] = [
  "outline",
  "draft",
  "audited",
  "locked",
] as const;

interface EditorRequest {
  selection: number;
  edits: number;
  sectionId: string | null;
}

function getParentOptions(sections: ManuscriptSection[], id: string | undefined) {
  if (!id) return sections;
  const children = new Map<string, string[]>();
  for (const section of sections) {
    if (!section.parentId) continue;
    const list = children.get(section.parentId) ?? [];
    list.push(section.id);
    children.set(section.parentId, list);
  }
  const blocked = new Set([id]);
  // Set iteration visits newly added children once, even in an old cyclic tree.
  for (const parent of blocked) {
    for (const child of children.get(parent) ?? []) blocked.add(child);
  }
  return sections.filter((section) => !blocked.has(section.id));
}

function verdictBadgeClass(status: ClaimAuditStatus): string {
  switch (status) {
    case "supported":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300";
    case "overclaimed":
      return "border-amber-500/40 bg-amber-500/15 text-amber-800 dark:text-amber-300";
    case "unsupported":
      return "border-orange-500/40 bg-orange-500/15 text-orange-800 dark:text-orange-300";
    case "contradicted":
      return "border-rose-500/40 bg-rose-500/15 text-rose-700 dark:text-rose-300";
    case "unverified":
      return "bg-muted text-muted-foreground";
  }
}

function lintSeverityClass(sev: LintSeverity): string {
  switch (sev) {
    case "error":
      return "border-rose-500/40 bg-rose-500/10 text-rose-700 dark:text-rose-300";
    case "warning":
      return "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300";
    case "info":
      return "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300";
  }
}

function slugifyTitle(title: string): string {
  const base = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return base || `sec-${Date.now()}`;
}

function glossaryToLines(glossary: Record<string, string>): string {
  return Object.entries(glossary)
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function linesToGlossary(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const rawLine of text.split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;
    const sep = line.indexOf(":");
    if (sep <= 0) continue;
    const k = line.slice(0, sep).trim();
    const v = line.slice(sep + 1).trim();
    if (k && v) out[k] = v;
  }
  return out;
}

interface OrderedSectionItem {
  section: ManuscriptSection;
  depth: number;
}

function buildOrderedSectionTree(sections: ManuscriptSection[]): OrderedSectionItem[] {
  const known = new Set(sections.map((s) => s.id));
  const byParent = new Map<string | null, ManuscriptSection[]>();
  for (const sec of sections) {
    const pid = sec.parentId && known.has(sec.parentId) ? sec.parentId : null;
    const bucket = byParent.get(pid) ?? [];
    bucket.push(sec);
    byParent.set(pid, bucket);
  }
  for (const bucket of byParent.values()) {
    bucket.sort((a, b) => a.ord - b.ord || a.id.localeCompare(b.id));
  }

  const out: OrderedSectionItem[] = [];
  const visited = new Set<string>();
  const walk = (parentId: string | null, depth: number) => {
    const kids = byParent.get(parentId) ?? [];
    for (const s of kids) {
      if (visited.has(s.id)) continue;
      visited.add(s.id);
      out.push({ section: s, depth });
      walk(s.id, depth + 1);
    }
  };
  walk(null, 0);
  for (const s of sections) {
    if (!visited.has(s.id)) {
      out.push({ section: s, depth: 0 });
    }
  }
  return out;
}

function computeDraftSelectionBounds(
  text: string,
  opts: { line?: number | null; token?: string | null },
): { start: number; end: number; approxLine: number } {
  const lines = text.split("\n");
  const token = opts.token?.trim() || null;

  if (opts.line && opts.line >= 1) {
    const lineIdx = Math.min(
      Math.max(0, Math.floor(opts.line) - 1),
      Math.max(0, lines.length - 1),
    );
    let lineStart = 0;
    for (let i = 0; i < lineIdx; i += 1) {
      lineStart += (lines[i]?.length ?? 0) + 1;
    }
    const lineText = lines[lineIdx] ?? "";
    if (token) {
      const inLineIdx = lineText.indexOf(token);
      if (inLineIdx >= 0) {
        return {
          start: lineStart + inLineIdx,
          end: lineStart + inLineIdx + token.length,
          approxLine: lineIdx + 1,
        };
      }
    }
    return {
      start: lineStart,
      end: lineStart + lineText.length,
      approxLine: lineIdx + 1,
    };
  }

  if (token) {
    const idx = text.indexOf(token);
    if (idx >= 0) {
      const approxLine = text.slice(0, idx).split("\n").length;
      return { start: idx, end: idx + token.length, approxLine };
    }
  }

  return { start: 0, end: 0, approxLine: 1 };
}

export interface WorkbenchManuscriptPanelProps {
  projectId: string;
  onExportCompiledArtifact: (artifact: ArtifactSummary, venue: AcademicVenue) => void;
  epistemicMode?: EpistemicMode;
  onEpistemicReport?: (report: EpistemicValidationReport) => void;
  autoRunAuditorToken?: number;
  onConsumeAutoRunAuditor?: () => void;
}

export function WorkbenchManuscriptPanel(props: WorkbenchManuscriptPanelProps) {
  return (
    <WorkbenchDeepLinkScope>
      <WorkbenchManuscriptPanelInner {...props} />
    </WorkbenchDeepLinkScope>
  );
}

function WorkbenchManuscriptPanelInner({
  projectId,
  onExportCompiledArtifact,
  epistemicMode,
  onEpistemicReport,
  autoRunAuditorToken = 0,
  onConsumeAutoRunAuditor,
}: WorkbenchManuscriptPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { searchParams, navigateToProjectTarget } = useWorkbenchDeepLink();

  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // Selected / edited section state
  const [selectedSectionId, setSelectedSectionId] = useState<string | null>(null);
  const [creatingNew, setCreatingNew] = useState(false);
  const [title, setTitle] = useState("");
  const [slug, setSlug] = useState("");
  const [parentId, setParentId] = useState<string>("");
  const [ord, setOrd] = useState<number>(0);
  const [status, setStatus] = useState<ManuscriptSectionStatus>("draft");
  const [draftMd, setDraftMd] = useState("");
  const [glossaryText, setGlossaryText] = useState("");
  const [baselineSection, setBaselineSection] = useState<ManuscriptSection | null>(null);
  const [compareSection, setCompareSection] = useState<ManuscriptSection | null>(null);
  const selectionRevision = useRef(0);
  const editRevision = useRef(0);
  const [deleteTarget, setDeleteTarget] = useState<ManuscriptSection | null>(null);
  const [pendingSwitch, setPendingSwitch] = useState<
    { kind: "select"; section: ManuscriptSection } | { kind: "new" } | null
  >(null);
  const draftTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const pendingEditorFocusRef = useRef<{
    sectionId: string;
    line?: number | null;
    token?: string | null;
  } | null>(null);
  const lastHandledUrlFocusRef = useRef<string>("");

  // Linter (opt-in React Query cache) & Claim Auditor state
  const [lintEnabledProjectId, setLintEnabledProjectId] = useState<string | null>(null);
  const lintRequested = Boolean(projectId) && lintEnabledProjectId === projectId;
  const [forceRecheck, setForceRecheck] = useState(false);
  const [lastAuditRun, setLastAuditRun] = useState<ClaimAuditorRunResult | null>(null);

  // P2 Grounded Drafter & Guarded Academic Polish state
  const [drafterFocus, setDrafterFocus] = useState("");
  const [lastDrafterRun, setLastDrafterRun] = useState<ManuscriptDrafterRunResult | null>(null);
  const [lastPolishResult, setLastPolishResult] = useState<PolishManuscriptSectionResult | null>(
    null,
  );
  const [showRejectedCandidate, setShowRejectedCandidate] = useState(false);

  const charterQuery = useQuery({
    queryKey: ["researchCharter", projectId],
    queryFn: () => researchWorkbenchApi.charterGet(projectId),
  });

  const sectionsQuery = useQuery({
    queryKey: ["researchManuscript", projectId],
    queryFn: async () => (await researchWorkbenchApi.manuscriptList(projectId)) ?? [],
  });

  const factsQuery = useQuery({
    queryKey: ["researchResultFacts", projectId],
    queryFn: async () => (await researchWorkbenchApi.resultFactsList(projectId)) ?? [],
  });

  const auditsQuery = useQuery({
    queryKey: ["researchClaimAudits", projectId],
    queryFn: async () => (await researchWorkbenchApi.claimAuditsList(projectId)) ?? [],
  });

  const lintQuery = useQuery({
    queryKey: ["researchManuscriptLint", projectId],
    queryFn: async () => (await researchWorkbenchApi.manuscriptLint(projectId)) ?? null,
    enabled: lintRequested,
  });

  useEffect(() => {
    if (lintQuery.error) {
      setActionError(errorText(lintQuery.error));
    }
  }, [errorText, lintQuery.error]);

  const lintReport = lintQuery.data ?? null;
  const isLintRunning = lintQuery.isFetching;

  const sections = useMemo(() => sectionsQuery.data ?? [], [sectionsQuery.data]);
  const orderedTree = useMemo(() => buildOrderedSectionTree(sections), [sections]);
  const facts = useMemo(() => factsQuery.data ?? [], [factsQuery.data]);
  const audits = useMemo(() => auditsQuery.data ?? [], [auditsQuery.data]);
  const targetVenue = normalizeAcademicVenue(charterQuery.data?.targetVenue ?? "neurips");

  const activeSection = useMemo(
    () => (creatingNew ? null : sections.find((s) => s.id === selectedSectionId) ?? null),
    [creatingNew, sections, selectedSectionId],
  );
  const selectedSectionIdRef = useRef<string | null>(selectedSectionId);
  const parentOptions = useMemo(
    () => getParentOptions(sections, activeSection?.id),
    [sections, activeSection?.id],
  );
  const captureEditor = useCallback((): EditorRequest => ({
    sectionId: selectedSectionIdRef.current,
    selection: selectionRevision.current,
    edits: editRevision.current,
  }), []);
  const markEdited = () => { editRevision.current += 1; };
  const isCurrentEditor = (request: EditorRequest) =>
    request.selection === selectionRevision.current &&
    request.sectionId === selectedSectionIdRef.current;
  useEffect(() => {
    selectedSectionIdRef.current = selectedSectionId;
  }, [selectedSectionId]);
  const isLockedSection = activeSection?.status === "locked" || status === "locked";

  const applySectionToForm = useCallback((sec: ManuscriptSection) => {
    setCompareSection(null);
    setBaselineSection(sec);
    setTitle(sec.title);
    setSlug(sec.slug);
    setParentId(sec.parentId ?? "");
    setOrd(sec.ord);
    setStatus(sec.status);
    setDraftMd(sec.draftMd);
    setGlossaryText(glossaryToLines(sec.glossary ?? {}));
  }, []);

  const isDirty = useMemo(() => {
    if (creatingNew) {
      return Boolean(
        title.trim() ||
          slug.trim() ||
          draftMd.trim() ||
          glossaryText.trim() ||
          parentId !== "",
      );
    }
    if (!baselineSection) return false;
    return (
      title !== baselineSection.title ||
      slug !== baselineSection.slug ||
      (parentId || "") !== (baselineSection.parentId ?? "") ||
      ord !== baselineSection.ord ||
      status !== baselineSection.status ||
      draftMd !== baselineSection.draftMd ||
      glossaryText !== glossaryToLines(baselineSection.glossary ?? {})
    );
  }, [baselineSection, creatingNew, draftMd, glossaryText, ord, parentId, slug, status, title]);

  // Auto-select first section once loaded
  useEffect(() => {
    if (creatingNew) return;
    if (sections.length === 0) {
      setSelectedSectionId(null);
      setBaselineSection(null);
      return;
    }
    if (!selectedSectionId || !sections.some((s) => s.id === selectedSectionId)) {
      const first = orderedTree[0]?.section ?? sections[0];
      setSelectedSectionId(first.id);
    }
  }, [creatingNew, orderedTree, sections, selectedSectionId]);

  // Populate editor fields only when section ID switches or editor has no unsaved dirty edits
  useEffect(() => {
    if (!activeSection) return;
    const idChanged = baselineSection?.id !== activeSection.id;
    if (idChanged) {
      applySectionToForm(activeSection);
      return;
    }
    if (!isDirty && baselineSection) {
      const serverChanged =
        baselineSection.version !== activeSection.version ||
        baselineSection.updatedAt !== activeSection.updatedAt ||
        baselineSection.title !== activeSection.title ||
        baselineSection.slug !== activeSection.slug ||
        (baselineSection.parentId ?? "") !== (activeSection.parentId ?? "") ||
        baselineSection.ord !== activeSection.ord ||
        baselineSection.status !== activeSection.status ||
        baselineSection.draftMd !== activeSection.draftMd ||
        glossaryToLines(baselineSection.glossary ?? {}) !==
          glossaryToLines(activeSection.glossary ?? {});
      if (serverChanged) {
        applySectionToForm(activeSection);
      }
    }
  }, [activeSection, applySectionToForm, baselineSection, isDirty]);

  const performStartNewSection = () => {
    selectionRevision.current += 1;
    setCompareSection(null);
    setCreatingNew(true);
    setBaselineSection(null);
    selectedSectionIdRef.current = null;
    setSelectedSectionId(null);
    setTitle("");
    setSlug("");
    setParentId("");
    setOrd(sections.length);
    setStatus("draft");
    setDraftMd("");
    setGlossaryText("");
    setLastDrafterRun(null);
    setLastPolishResult(null);
    setShowRejectedCandidate(false);
    setActionError(null);
    setNotice(null);
  };

  const startNewSection = () => {
    if (creatingNew && !isDirty) return;
    if (isDirty) {
      setPendingSwitch({ kind: "new" });
      return;
    }
    performStartNewSection();
  };

  const performSelectExistingSection = useCallback(
    (sec: ManuscriptSection) => {
      selectionRevision.current += 1;
      setNotice(null);
      setCreatingNew(false);
      selectedSectionIdRef.current = sec.id;
      setSelectedSectionId(sec.id);
      applySectionToForm(sec);
      setLastDrafterRun(null);
      setLastPolishResult(null);
      setShowRejectedCandidate(false);
      setActionError(null);
    },
    [applySectionToForm],
  );

  const selectExistingSection = (sec: ManuscriptSection) => {
    if (!creatingNew && selectedSectionId === sec.id) return;
    if (isDirty) {
      setPendingSwitch({ kind: "select", section: sec });
      return;
    }
    performSelectExistingSection(sec);
  };

  const acceptSavedSection = (saved: ManuscriptSection, request: EditorRequest) => {
    qc.setQueryData<ManuscriptSection[]>(["researchManuscript", saved.projectId], (old = []) =>
      old.some((s) => s.id === saved.id)
        ? old.map((s) => (s.id === saved.id && s.version <= saved.version ? saved : s))
        : [...old, saved],
    );
    if (!isCurrentEditor(request)) return false;
    if (!request.sectionId) {
      setCreatingNew(false);
      selectedSectionIdRef.current = saved.id;
      setSelectedSectionId(saved.id);
    }
    if (request.edits !== editRevision.current) {
      // Advance the version for the next save without replacing local changes.
      setBaselineSection(saved);
      setCompareSection(saved);
      setNotice(t("researchWorkbench.manuscript.updatedWhileEditing"));
      return false;
    }
    applySectionToForm(saved);
    return true;
  };

  const saveSectionMutation = useMutation({
    mutationFn: (request: EditorRequest) => {
      const cleanTitle = title.trim();
      const cleanSlug = slug.trim() || slugifyTitle(cleanTitle);
      return researchWorkbenchApi.manuscriptUpsert({
        id: request.sectionId,
        expectedVersion: baselineSection?.version,
        projectId,
        parentId: parentId || null,
        ord: Number.isFinite(ord) ? ord : 0,
        slug: cleanSlug,
        title: cleanTitle,
        draftMd,
        glossary: linesToGlossary(glossaryText),
        status,
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (saved, request) => {
      if (acceptSavedSection(saved, request)) {
        setNotice(t("researchWorkbench.manuscript.sectionSaved", { version: saved.version }));
      }
      await invalidateResearchManuscriptSectionMutation(qc, saved.projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteSectionMutation = useMutation({
    mutationFn: (sectionId: string) =>
      researchWorkbenchApi.manuscriptDelete(projectId, sectionId),
    onMutate: () => setActionError(null),
    onSuccess: async (_res, deletedId) => {
      setDeleteTarget(null);
      if (selectedSectionIdRef.current === deletedId) {
        selectedSectionIdRef.current = null;
        setSelectedSectionId(null);
        setBaselineSection(null);
      }
      await invalidateResearchManuscriptSectionMutation(qc, projectId);
    },
    onError: (err) => {
      setDeleteTarget(null);
      setActionError(errorText(err));
    },
  });

  const handleTriggerLint = useCallback(async () => {
    if (sections.length === 0 || lintQuery.isFetching) return;
    setActionError(null);
    setNotice(null);
    if (!lintRequested) {
      setLintEnabledProjectId(projectId);
      return;
    }
    const res = await lintQuery.refetch();
    if (res.error) {
      setActionError(errorText(res.error));
    }
  }, [errorText, lintQuery, lintRequested, projectId, sections.length]);

  const runAuditorMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.runClaimAuditor(
        {
          projectId,
          forceRecheck,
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
      setLastAuditRun(res);
      if (res.outcome?.epistemicReport) {
        onEpistemicReport?.(res.outcome.epistemicReport);
      }
      setNotice(
        res.llmCalled
          ? t("researchWorkbench.manuscript.auditorCompleteNotice", {
              delta: res.deltaClaimsCount,
              skipped: res.skippedClaimsCount,
            })
          : t("researchWorkbench.manuscript.auditorSkippedAllNotice", {
              skipped: res.skippedClaimsCount,
            }),
      );
      await invalidateResearchTaskOutput(qc, {
        skillId: "claim-citation-auditor",
        status: "completed",
        scopeKind: "research_project",
        scopeId: projectId,
      });
      qc.setQueryData<ManuscriptLintReport | null>(
        ["researchManuscriptLint", projectId],
        res.lintReport,
      );
    },
    onError: (err) => setActionError(errorText(err)),
  });

  useConsumeAutoRunToken(
    autoRunAuditorToken,
    onConsumeAutoRunAuditor,
    !runAuditorMutation.isPending,
    () => runAuditorMutation.mutate(),
  );

  const compileExportMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.manuscriptCompileArtifact({
        projectId,
        resolveFacts: true,
        includeGlossary: true,
      }),
    onMutate: () => setActionError(null),
    onSuccess: async (compiled) => {
      await invalidateResearchManuscriptCompileMutation(qc, projectId);
      onExportCompiledArtifact(compiled.summary, targetVenue);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const flushDirtyDraftBeforeAction = async (
    sec: ManuscriptSection,
    request: EditorRequest,
  ): Promise<ManuscriptSection> => {
    const sectionDirty =
      title !== sec.title ||
      slug !== sec.slug ||
      (parentId || "") !== (sec.parentId ?? "") ||
      ord !== sec.ord ||
      status !== sec.status ||
      draftMd !== sec.draftMd ||
      glossaryText !== glossaryToLines(sec.glossary ?? {});
    if (!sectionDirty) return sec;
    const cleanTitle = title.trim() || sec.title;
    const cleanSlug = slug.trim() || sec.slug || slugifyTitle(cleanTitle);
    const saved = await researchWorkbenchApi.manuscriptUpsert({
      id: sec.id,
      expectedVersion: baselineSection?.version ?? sec.version,
      projectId,
      parentId: parentId || null,
      ord: Number.isFinite(ord) ? ord : sec.ord,
      slug: cleanSlug,
      title: cleanTitle,
      draftMd,
      glossary: linesToGlossary(glossaryText),
      status,
    });
    acceptSavedSection(saved, request);
    await invalidateResearchManuscriptSectionMutation(qc, projectId);
    return saved;
  };

  const runDrafterMutation = useMutation({
    mutationFn: async (request: EditorRequest) => {
      if (!activeSection) throw new Error("Select a saved section first");
      if (activeSection.status === "locked" || status === "locked") {
        throw new Error(t("p2Research.drafter.lockedSectionHint"));
      }
      const current = await flushDirtyDraftBeforeAction(activeSection, request);
      if (current.status === "locked") {
        throw new Error(t("p2Research.drafter.lockedSectionHint"));
      }
      return researchWorkbenchApi.runManuscriptDrafter(
        {
          projectId,
          sectionId: current.id,
          userFocus: drafterFocus.trim() || null,
          ...(epistemicMode ? { epistemicMode } : {}),
          outLang: i18n.language,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
      setLastPolishResult(null);
    },
    onSuccess: async (res, request) => {
      if (acceptSavedSection(res.section, request)) {
        setLastDrafterRun(res);
        setNotice(
          t("p2Research.drafter.draftSuccessNotice", {
            version: res.section.version,
            claims: res.unverifiedClaims.length,
          }),
        );
      }
      if (res.outcome?.epistemicReport) {
        onEpistemicReport?.(res.outcome.epistemicReport);
      }
      await invalidateResearchTaskOutput(qc, {
        skillId: "manuscript-drafter",
        status: "completed",
        scopeKind: "research_project",
        scopeId: projectId,
      });
      qc.setQueryData<ManuscriptLintReport | null>(
        ["researchManuscriptLint", projectId],
        res.lintReport,
      );
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const runPolishMutation = useMutation({
    mutationFn: async (request: EditorRequest) => {
      if (!activeSection) throw new Error("Select a saved section first");
      if (activeSection.status === "locked" || status === "locked") {
        throw new Error(t("p2Research.drafter.lockedSectionHint"));
      }
      const current = await flushDirtyDraftBeforeAction(activeSection, request);
      if (current.status === "locked") {
        throw new Error(t("p2Research.drafter.lockedSectionHint"));
      }
      return researchWorkbenchApi.polishManuscriptSection({
        projectId,
        sectionId: current.id,
        targetVenue,
        outLang: i18n.language,
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
      setShowRejectedCandidate(false);
    },
    onSuccess: async (res, request) => {
      if (res.applied) {
        if (acceptSavedSection(res.section, request)) {
          setLastPolishResult(res);
          setNotice(t("p2Research.polish.passedNotice", { version: res.section.version }));
        }
        await invalidateResearchManuscriptPolishMutation(qc, projectId);
      } else if (isCurrentEditor(request)) {
        setLastPolishResult(res);
      }
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const applyFocusToDraftTextarea = useCallback(
    (text: string, opts: { line?: number | null; token?: string | null }) => {
      const el = draftTextareaRef.current;
      if (!el) return;
      const { start, end, approxLine } = computeDraftSelectionBounds(text, opts);
      el.focus();
      try {
        el.setSelectionRange(start, end);
      } catch {
        // Ignore if selection range is unsupported
      }
      el.scrollTop = Math.max(0, (approxLine - 2) * 20);
      if (typeof el.scrollIntoView === "function") {
        el.scrollIntoView({ block: "nearest" });
      }
    },
    [],
  );

  const jumpToManuscriptLocation = useCallback(
    (
      targetSection: ManuscriptSection,
      opts: { line?: number | null; token?: string | null },
    ) => {
      if (!creatingNew && selectedSectionId === targetSection.id) {
        applyFocusToDraftTextarea(draftMd, opts);
        return;
      }
      pendingEditorFocusRef.current = {
        sectionId: targetSection.id,
        line: opts.line,
        token: opts.token,
      };
      if (isDirty) {
        setPendingSwitch({ kind: "select", section: targetSection });
        return;
      }
      performSelectExistingSection(targetSection);
    },
    [
      applyFocusToDraftTextarea,
      creatingNew,
      draftMd,
      isDirty,
      performSelectExistingSection,
      selectedSectionId,
    ],
  );

  useEffect(() => {
    const pending = pendingEditorFocusRef.current;
    if (!pending || creatingNew || !activeSection) return;
    if (activeSection.id !== pending.sectionId) return;
    if (baselineSection?.id !== activeSection.id) return;
    pendingEditorFocusRef.current = null;
    applyFocusToDraftTextarea(draftMd, {
      line: pending.line,
      token: pending.token,
    });
  }, [activeSection, applyFocusToDraftTextarea, baselineSection?.id, creatingNew, draftMd]);

  // Hydrate URL deep-link params (?section=...&line=...&claim=...)
  const urlSectionParam = searchParams.get("section")?.trim() || null;
  const urlClaimParam = searchParams.get("claim")?.trim() || null;
  const urlLineRaw = searchParams.get("line");
  const urlLineParam = urlLineRaw ? Number.parseInt(urlLineRaw, 10) : null;

  useEffect(() => {
    if (!urlSectionParam && !urlClaimParam && !urlLineParam) {
      lastHandledUrlFocusRef.current = "";
      return;
    }
    if (sections.length === 0) return;

    const focusKey = `${urlSectionParam ?? ""}|${urlClaimParam ?? ""}|${urlLineParam ?? ""}`;
    if (lastHandledUrlFocusRef.current === focusKey) return;

    let targetSec: ManuscriptSection | null = null;
    if (urlSectionParam) {
      targetSec =
        sections.find((s) => s.id === urlSectionParam || s.slug === urlSectionParam) ?? null;
    }
    if (!targetSec && urlClaimParam) {
      const claimAudit = audits.find(
        (a) => a.claimCode.toUpperCase() === urlClaimParam.toUpperCase(),
      );
      if (claimAudit?.sectionId) {
        targetSec = sections.find((s) => s.id === claimAudit.sectionId) ?? null;
      }
      if (!targetSec) {
        targetSec =
          sections.find((s) => s.draftMd.includes(`[claim:${urlClaimParam}]`)) ?? null;
      }
    }
    if (!targetSec) {
      targetSec = activeSection ?? orderedTree[0]?.section ?? sections[0] ?? null;
    }
    if (!targetSec) return;

    lastHandledUrlFocusRef.current = focusKey;
    jumpToManuscriptLocation(targetSec, {
      line: Number.isFinite(urlLineParam) && (urlLineParam ?? 0) >= 1 ? urlLineParam : null,
      token: urlClaimParam ? `[claim:${urlClaimParam}]` : null,
    });
  }, [
    activeSection,
    audits,
    jumpToManuscriptLocation,
    orderedTree,
    sections,
    urlClaimParam,
    urlLineParam,
    urlSectionParam,
  ]);

  // Conflict-free Manuscript keyboard shortcuts: Ctrl/Cmd+S (Save) & Ctrl/Cmd+Shift+L (Lint)
  const saving = saveSectionMutation.isPending || runDrafterMutation.isPending || runPolishMutation.isPending;
  const handleSaveSectionShortcut = useCallback(() => {
    if (!(creatingNew || activeSection)) return;
    if (!isDirty) return;
    if (!title.trim() || saving) return;
    saveSectionMutation.mutate(captureEditor());
  }, [activeSection, captureEditor, creatingNew, isDirty, saveSectionMutation, saving, title]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        isResearchShortcutBlocked(event, {
          allowInEditable: true,
          allowModKey: true,
        }) ||
        hasAnyOpenDialogOverlay()
      ) {
        return;
      }
      if (!isModKey(event)) return;

      const lower = event.key.toLowerCase();
      if (!event.shiftKey && lower === "s") {
        event.preventDefault();
        handleSaveSectionShortcut();
        return;
      }
      if (event.shiftKey && lower === "l") {
        event.preventDefault();
        void handleTriggerLint();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleSaveSectionShortcut, handleTriggerLint]);

  const insertFactPlaceholder = (factCode: string) => {
    markEdited();
    const token = `{{fact:${factCode}}}`;
    const el = draftTextareaRef.current;
    if (!el) {
      setDraftMd((prev) => (prev ? `${prev} ${token}` : token));
      return;
    }
    const start = el.selectionStart ?? draftMd.length;
    const end = el.selectionEnd ?? draftMd.length;
    const next = `${draftMd.slice(0, start)}${token}${draftMd.slice(end)}`;
    setDraftMd(next);
    requestAnimationFrame(() => {
      el.focus();
      const pos = start + token.length;
      el.setSelectionRange(pos, pos);
    });
  };

  const auditsBySection = useMemo(() => {
    const map = new Map<string, ClaimAudit[]>();
    for (const a of audits) {
      const key = a.sectionId ?? "__unassigned__";
      const list = map.get(key) ?? [];
      list.push(a);
      map.set(key, list);
    }
    return map;
  }, [audits]);

  const verdictCounts = useMemo(() => {
    const out: Record<ClaimAuditStatus, number> = {
      supported: 0,
      overclaimed: 0,
      unsupported: 0,
      contradicted: 0,
      unverified: 0,
    };
    for (const a of audits) {
      out[a.auditStatus] = (out[a.auditStatus] ?? 0) + 1;
    }
    return out;
  }, [audits]);

  return (
    <div className="space-y-4" data-testid="workbench-manuscript-panel">
      {/* Action Toolbar */}
      <Card>
        <CardContent className="flex flex-wrap items-center justify-between gap-2 pt-4 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="run-rust-linter-btn"
              title={t("researchFlow.shortcuts.manuscriptLintHint")}
              disabled={isLintRunning || sections.length === 0}
              onClick={() => void handleTriggerLint()}
            >
              {isLintRunning ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <FileCode2 className="size-3.5" />
              )}
              {t("researchWorkbench.manuscript.runLinterBtn")}
              <WorkbenchShortcutKbd
                label={t("researchFlow.shortcuts.manuscriptLintKeyBadge")}
                testId="manuscript-lint-kbd"
                className="ml-1"
              />
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="run-claim-auditor-btn"
              disabled={runAuditorMutation.isPending || sections.length === 0}
              onClick={() => runAuditorMutation.mutate()}
            >
              {runAuditorMutation.isPending ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <ShieldCheck className="size-3.5" />
              )}
              {t("researchWorkbench.manuscript.runAuditorBtn")}
            </Button>
            <label className="inline-flex items-center gap-1.5 text-muted-foreground">
              <input
                type="checkbox"
                data-testid="auditor-force-recheck-checkbox"
                checked={forceRecheck}
                onChange={(e) => setForceRecheck(e.target.checked)}
              />
              {t("researchWorkbench.manuscript.forceRecheck")}
            </label>
          </div>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            data-testid="export-venue-latex-btn"
            disabled={compileExportMutation.isPending || sections.length === 0}
            onClick={() => compileExportMutation.mutate()}
          >
            {compileExportMutation.isPending ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Download className="size-3.5" />
            )}
            {t("researchWorkbench.manuscript.exportVenueBtn", {
              venue: targetVenue.toUpperCase(),
            })}
          </Button>
        </CardContent>
      </Card>

      <WorkbenchNoticeBanner
        error={actionError}
        notice={notice}
        errorTestId="manuscript-error-banner"
        noticeTestId="manuscript-status-notice"
      />

      {/* Main Split: Section Tree (Left) + Editor (Right) */}
      <div className="grid gap-4 lg:grid-cols-12">
        {/* Section Tree */}
        <Card className="lg:col-span-4" data-testid="manuscript-tree-card">
          <CardHeader className="flex flex-row items-center justify-between gap-2 pb-3">
            <CardTitle className="text-sm">
              {t("researchWorkbench.manuscript.sectionsTitle")} ({sections.length})
            </CardTitle>
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="new-section-btn"
              onClick={startNewSection}
            >
              <Plus className="size-3.5" />
              {t("researchWorkbench.manuscript.newSectionBtn")}
            </Button>
          </CardHeader>
          <CardContent className="space-y-1.5 text-xs">
            {orderedTree.length === 0 ? (
              <p className="py-6 text-center text-muted-foreground">
                {t("researchWorkbench.manuscript.noSections")}
              </p>
            ) : (
              orderedTree.map(({ section, depth }) => {
                const secAudits = auditsBySection.get(section.id) ?? [];
                const hasBlocking = secAudits.some(
                  (a) => a.auditStatus === "unsupported" || a.auditStatus === "contradicted",
                );
                const selected = !creatingNew && selectedSectionId === section.id;
                return (
                  <div
                    key={section.id}
                    style={{ paddingLeft: `${Math.min(depth, 3) * 14}px` }}
                  >
                    <div
                      className={cn(
                        "flex items-center justify-between gap-1 rounded-md border px-2.5 py-2 transition-colors",
                        selected
                          ? "border-primary bg-primary/10"
                          : "border-border/70 hover:bg-muted/50",
                      )}
                    >
                      <button
                        type="button"
                        data-testid={`section-tree-item-${section.id}`}
                        onClick={() => selectExistingSection(section)}
                        className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
                      >
                        <FileText className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="truncate font-medium">{section.title}</span>
                      </button>
                      <div className="flex shrink-0 items-center gap-1">
                        {hasBlocking && (
                          <span
                            title={t("researchWorkbench.manuscript.blockingClaimsHint")}
                            className="size-2 rounded-full bg-rose-500"
                          />
                        )}
                        <Badge className="bg-muted text-[10px]">v{section.version}</Badge>
                        <Button
                          type="button"
                          size="sm"
                          variant="ghost"
                          className="h-6 w-6 p-0 text-muted-foreground hover:text-destructive"
                          data-testid={`delete-section-${section.id}`}
                          onClick={() => setDeleteTarget(section)}
                        >
                          <Trash2 className="size-3" />
                        </Button>
                      </div>
                    </div>
                  </div>
                );
              })
            )}
          </CardContent>
        </Card>

        {/* Section Editor */}
        <Card className="lg:col-span-8" data-testid="manuscript-editor-card">
          <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
            <div>
              <CardTitle className="text-sm">
                {creatingNew
                  ? t("researchWorkbench.manuscript.creatingSection")
                  : activeSection
                    ? `${activeSection.title} (v${activeSection.version})`
                    : t("researchWorkbench.manuscript.selectOrCreateSection")}
              </CardTitle>
              <CardDescription className="text-xs">
                {t("researchWorkbench.manuscript.editorHint")}
              </CardDescription>
            </div>
            {(creatingNew || activeSection) && (
              <Button
                type="button"
                size="sm"
                data-testid="save-section-btn"
                title={t("researchFlow.shortcuts.manuscriptSaveHint")}
                disabled={!title.trim() || saving}
                onClick={() => saveSectionMutation.mutate(captureEditor())}
              >
                {saveSectionMutation.isPending ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <Save className="size-3.5" />
                )}
                {t("researchWorkbench.manuscript.saveSectionBtn")}
                <WorkbenchShortcutKbd
                  label={t("researchFlow.shortcuts.manuscriptSaveKeyBadge")}
                  testId="manuscript-save-kbd"
                  className="ml-1 border-primary-foreground/30 bg-primary-foreground/15 text-primary-foreground"
                />
              </Button>
            )}
          </CardHeader>
          <CardContent className="space-y-3 text-xs">
            {!creatingNew && !activeSection ? (
              <div className="py-10 text-center text-muted-foreground">
                <Button type="button" size="sm" onClick={startNewSection}>
                  <Plus className="size-3.5" />
                  {t("researchWorkbench.manuscript.createFirstSection")}
                </Button>
              </div>
            ) : (
              <>
                {compareSection && compareSection.id === activeSection?.id && (
                  <details className="rounded-lg border p-3" data-testid="section-saved-comparison">
                    <summary className="cursor-pointer font-medium">
                      {t("researchWorkbench.manuscript.compareSaved")} · v{compareSection.version}
                    </summary>
                    <p className="mt-2 font-medium">{compareSection.title}</p>
                    <pre className="mt-2 max-h-64 overflow-auto whitespace-pre-wrap break-words">
                      {compareSection.draftMd}
                    </pre>
                  </details>
                )}
                <div onChangeCapture={markEdited} className="grid gap-2 sm:grid-cols-4">
                  <div className="space-y-1 sm:col-span-2">
                    <Label className="text-[11px]">
                      {t("researchWorkbench.manuscript.titleLabel")}
                    </Label>
                    <Input
                      data-testid="section-title-input"
                      value={title}
                      onChange={(e) => {
                        setTitle(e.target.value);
                        if (creatingNew) setSlug(slugifyTitle(e.target.value));
                      }}
                      placeholder="Introduction"
                      className="h-8 text-xs"
                    />
                  </div>
                  <div className="space-y-1">
                    <Label className="text-[11px]">
                      {t("researchWorkbench.manuscript.slugLabel")}
                    </Label>
                    <Input
                      data-testid="section-slug-input"
                      value={slug}
                      onChange={(e) => setSlug(e.target.value)}
                      placeholder="introduction"
                      className="h-8 font-mono text-xs"
                    />
                  </div>
                  <div className="space-y-1">
                    <Label className="text-[11px]">
                      {t("researchWorkbench.manuscript.statusLabel")}
                    </Label>
                    <Select
                      data-testid="section-status-select"
                      value={status}
                      onChange={(e) => setStatus(e.target.value as ManuscriptSectionStatus)}
                      className="h-8 text-xs"
                    >
                      {SECTION_STATUSES.map((st) => (
                        <option key={st} value={st}>
                          {t(`researchWorkbench.manuscript.statuses.${st}`)}
                        </option>
                      ))}
                    </Select>
                  </div>
                </div>

                <div onChangeCapture={markEdited} className="grid gap-2 sm:grid-cols-4">
                  <div className="space-y-1 sm:col-span-3">
                    <Label className="text-[11px]">
                      {t("researchWorkbench.manuscript.parentLabel")}
                    </Label>
                    <Select
                      data-testid="section-parent-select"
                      value={parentId}
                      onChange={(e) => setParentId(e.target.value)}
                      className="h-8 text-xs"
                    >
                      <option value="">{t("researchWorkbench.manuscript.topLevel")}</option>
                      {parentOptions.map((s) => (
                        <option key={s.id} value={s.id}>
                          {s.title}
                        </option>
                      ))}
                    </Select>
                  </div>
                  <div className="space-y-1">
                    <Label className="text-[11px]">
                      {t("researchWorkbench.manuscript.orderLabel")}
                    </Label>
                    <Input
                      type="number"
                      value={ord}
                      onChange={(e) => setOrd(Number(e.target.value))}
                      className="h-8 text-xs"
                    />
                  </div>
                </div>

                {/* Quick-Insert Result Fact Chips */}
                {facts.length > 0 && (
                  <div className="space-y-1">
                    <Label className="text-[11px] text-muted-foreground">
                      {t("researchWorkbench.manuscript.insertFactChips")}
                    </Label>
                    <div className="flex flex-wrap gap-1.5" data-testid="fact-chips-bar">
                      {facts.slice(0, 20).map((f) => (
                        <button
                          key={f.id}
                          type="button"
                          data-testid={`insert-fact-chip-${f.factCode}`}
                          onClick={() => insertFactPlaceholder(f.factCode)}
                          className="rounded border border-primary/30 bg-primary/5 px-2 py-0.5 font-mono text-[11px] text-primary hover:bg-primary/15"
                        >
                          {`{{fact:${f.factCode}}}`} · {f.metric}: {f.value}
                          {f.unit ?? ""}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {/* P2 Grounded Section Drafter & Guarded Academic Polish */}
                {!creatingNew && activeSection && (
                  <div
                    data-testid="section-ai-writing-bar"
                    className="space-y-2 rounded-lg border border-border bg-muted/20 p-2.5"
                  >
                    <div className="flex flex-wrap items-center gap-2">
                      <Input
                        data-testid="drafter-focus-input"
                        value={drafterFocus}
                        onChange={(e) => setDrafterFocus(e.target.value)}
                        placeholder={t("p2Research.drafter.focusPlaceholder")}
                        className="ks-glass-field h-8 min-w-[220px] flex-1 text-xs"
                      />
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid="run-manuscript-drafter-btn"
                        disabled={isLockedSection || saving}
                        onClick={() => runDrafterMutation.mutate(captureEditor())}
                      >
                        {runDrafterMutation.isPending ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <PenTool className="size-3.5" />
                        )}
                        {runDrafterMutation.isPending
                          ? t("p2Research.drafter.drafting")
                          : t("p2Research.drafter.draftSectionBtn")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="secondary"
                        data-testid="run-guarded-polish-btn"
                        disabled={isLockedSection || saving || !draftMd.trim()}
                        onClick={() => runPolishMutation.mutate(captureEditor())}
                      >
                        {runPolishMutation.isPending ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <Sparkles className="size-3.5" />
                        )}
                        {runPolishMutation.isPending
                          ? t("p2Research.polish.polishing")
                          : t("p2Research.polish.polishSectionBtn")}
                      </Button>
                    </div>

                    {isLockedSection && (
                      <div
                        data-testid="section-locked-banner"
                        className="flex items-center gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-800 dark:text-amber-200"
                      >
                        <Lock className="size-3.5 shrink-0" />
                        <span>{t("p2Research.drafter.lockedSectionHint")}</span>
                      </div>
                    )}

                    {lastDrafterRun && (
                      <div
                        data-testid="drafter-result-banner"
                        className="space-y-1 rounded-md border border-blue-500/30 bg-blue-500/10 p-2.5 text-[11px] text-blue-800 dark:text-blue-200"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2 font-medium">
                          <span>{t("p2Research.drafter.summaryTitle")}</span>
                          <Badge className="ks-glass-surface text-[10px]">
                            v{lastDrafterRun.section.version} · {lastDrafterRun.section.status}
                          </Badge>
                        </div>
                        {lastDrafterRun.outcome.finalText && (
                          <p className="whitespace-pre-wrap">{lastDrafterRun.outcome.finalText}</p>
                        )}
                        <p className="text-muted-foreground">
                          {t("p2Research.drafter.unverifiedResetHint", {
                            claims: lastDrafterRun.unverifiedClaims.length,
                          })}
                        </p>
                      </div>
                    )}

                    {lastPolishResult && lastPolishResult.applied && (
                      <div
                        data-testid="polish-invariant-passed-badge"
                        className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-emerald-500/40 bg-emerald-500/10 px-2.5 py-2 text-[11px] text-emerald-700 dark:text-emerald-300"
                      >
                        <div className="flex flex-wrap items-center gap-2">
                          <Badge className="border-emerald-500/40 bg-emerald-500/20 text-[10px] text-emerald-800 dark:text-emerald-200">
                            <CheckCircle2 className="mr-1 size-3" />
                            {t("p2Research.polish.passedBadge")}
                          </Badge>
                          <span>
                            {t("p2Research.polish.passedCounts", {
                              cites: lastPolishResult.invariants.afterCounts.chunkCitations,
                              bibs: lastPolishResult.invariants.afterCounts.bibCitations,
                              facts: lastPolishResult.invariants.afterCounts.factMarkers,
                              claims: lastPolishResult.invariants.afterCounts.claimMarkers,
                              math: lastPolishResult.invariants.afterCounts.mathFormulas,
                              nums: lastPolishResult.invariants.afterCounts.numericTokens,
                            })}
                          </span>
                        </div>
                        {lastPolishResult.retriesUsed > 0 && (
                          <Badge className="ks-glass-surface text-[10px]">
                            {t("p2Research.polish.retriesLabel", {
                              count: lastPolishResult.retriesUsed,
                            })}
                          </Badge>
                        )}
                      </div>
                    )}

                    {lastPolishResult && !lastPolishResult.applied && (
                      <div
                        role="alert"
                        data-testid="polish-invariant-rejected-banner"
                        className="space-y-2 rounded-md border border-rose-500/40 bg-rose-500/10 p-2.5 text-[11px] text-rose-700 dark:text-rose-300"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2 font-semibold">
                          <span className="flex items-center gap-1.5">
                            <ShieldAlert className="size-3.5 shrink-0" />
                            {t("p2Research.polish.rejectedTitle")}
                          </span>
                          <Badge className="border-rose-500/40 bg-rose-500/20 text-[10px]">
                            {t("p2Research.polish.retriesLabel", {
                              count: lastPolishResult.retriesUsed,
                            })}
                          </Badge>
                        </div>
                        <p>
                          {t("p2Research.polish.rejectedDesc", {
                            count: lastPolishResult.violations.length,
                          })}
                        </p>
                        <ul className="list-disc space-y-0.5 pl-4 font-mono text-[10px]">
                          {lastPolishResult.violations.map((v, idx) => (
                            <li
                              key={`${v.category}-${v.token}-${idx}`}
                              data-testid="polish-violation-item"
                            >
                              {t("p2Research.polish.violationFormat", {
                                category: v.category,
                                message: v.message,
                              })}
                            </li>
                          ))}
                        </ul>
                        {lastPolishResult.candidateText && (
                          <div>
                            <button
                              type="button"
                              data-testid="polish-toggle-candidate-btn"
                              onClick={() => setShowRejectedCandidate((prev) => !prev)}
                              className="underline hover:opacity-80"
                            >
                              {t("p2Research.polish.candidatePreviewToggle")}
                            </button>
                            {showRejectedCandidate && (
                              <pre
                                data-testid="polish-rejected-candidate"
                                className="ks-glass-field mt-1.5 max-h-40 overflow-auto whitespace-pre-wrap rounded-lg border border-rose-500/30 p-2 font-mono text-[10px] text-foreground"
                              >
                                {lastPolishResult.candidateText}
                              </pre>
                            )}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                )}

                <div className="space-y-1">
                  <Label className="text-[11px]">
                    {t("researchWorkbench.manuscript.draftMdLabel")}
                  </Label>
                  <Textarea
                    ref={draftTextareaRef}
                    data-testid="section-draft-textarea"
                    rows={10}
                    value={draftMd}
                    onChangeCapture={markEdited}
                    onChange={(e) => setDraftMd(e.target.value)}
                    placeholder={t("researchWorkbench.manuscript.draftPlaceholder")}
                    className="font-mono text-xs leading-5"
                  />
                </div>

                <div className="space-y-1">
                  <Label className="text-[11px]">
                    {t("researchWorkbench.manuscript.glossaryLabel")}
                  </Label>
                  <Textarea
                    rows={2}
                    value={glossaryText}
                    onChangeCapture={markEdited}
                    onChange={(e) => setGlossaryText(e.target.value)}
                    placeholder="SFA: Sparse Flash Attention"
                    className="font-mono text-xs"
                  />
                </div>
              </>
            )}
          </CardContent>
        </Card>
      </div>

      {/* Deterministic Rust Linter Results */}
      {lintReport && (
        <Card data-testid="manuscript-lint-report">
          <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
            <div>
              <CardTitle className="flex items-center gap-2 text-sm">
                <FileCode2 className="size-4 text-primary" />
                {t("researchWorkbench.manuscript.lintReportTitle")} ({lintReport.targetVenue.toUpperCase()})
              </CardTitle>
              <CardDescription className="text-xs">
                {t("researchWorkbench.manuscript.lintZeroTokenDesc")}
              </CardDescription>
            </div>
            <div className="flex items-center gap-1.5 text-xs">
              <Badge className={lintSeverityClass("error")} data-testid="lint-error-count">
                {lintReport.errorCount} {t("researchWorkbench.manuscript.lintErrors")}
              </Badge>
              <Badge className={lintSeverityClass("warning")} data-testid="lint-warning-count">
                {lintReport.warningCount} {t("researchWorkbench.manuscript.lintWarnings")}
              </Badge>
              <Badge className={lintSeverityClass("info")}>
                {lintReport.infoCount} {t("researchWorkbench.manuscript.lintInfo")}
              </Badge>
            </div>
          </CardHeader>
          <CardContent>
            {lintReport.issues.length === 0 ? (
              <div className="flex items-center gap-2 text-xs text-emerald-700 dark:text-emerald-300">
                <CheckCircle2 className="size-4" />
                {t("researchWorkbench.manuscript.lintClean")}
              </div>
            ) : (
              <ul className="space-y-2 text-xs" data-testid="lint-issues-list">
                {lintReport.issues.map((issue, idx) => {
                  const issueSection = issue.sectionId
                    ? sections.find((s) => s.id === issue.sectionId) ?? null
                    : null;
                  const issueFactCodes = extractReferencedFactCodes(
                    issue.message,
                    issue.snippet,
                  );
                  const isFactIssue =
                    issue.code.toLowerCase().includes("fact") || issueFactCodes.length > 0;
                  const isCharterOrVenueIssue =
                    issue.code.startsWith("venue_checklist") ||
                    issue.code.includes("charter") ||
                    issue.code.includes("venue");

                  return (
                    <li
                      key={`${issue.code}-${issue.sectionId ?? "global"}-${idx}`}
                      data-testid={`lint-issue-${issue.code}`}
                      className={cn("rounded-md border p-2.5", lintSeverityClass(issue.severity))}
                    >
                      <div className="flex flex-wrap items-center gap-2 font-medium">
                        {issue.severity === "error" ? (
                          <XCircle className="size-3.5 shrink-0" />
                        ) : issue.severity === "warning" ? (
                          <AlertTriangle className="size-3.5 shrink-0" />
                        ) : (
                          <Info className="size-3.5 shrink-0" />
                        )}
                        <span className="font-mono text-[11px]">{issue.code}</span>
                        {issue.sectionTitle && <span>· {issue.sectionTitle}</span>}
                        {issue.line && <span>(L{issue.line})</span>}
                      </div>
                      <p className="mt-1 text-xs">{issue.message}</p>
                      {issue.snippet && (
                        <pre className="ks-glass-field mt-1 overflow-x-auto rounded-lg px-2 py-1 font-mono text-[11px] text-foreground">
                          {issue.snippet}
                        </pre>
                      )}
                      {(issueSection || isFactIssue || isCharterOrVenueIssue) && (
                        <div className="mt-2 flex flex-wrap items-center gap-1.5">
                          {issueSection && (
                            <Button
                              type="button"
                              size="sm"
                              variant="outline"
                              data-testid={`lint-jump-${issue.code}`}
                              className="h-6 px-2 text-[11px]"
                              onClick={() =>
                                jumpToManuscriptLocation(issueSection, {
                                  line: issue.line,
                                  token: issue.snippet,
                                })
                              }
                            >
                              {issue.line
                                ? t("researchFlow.handoffs.jumpToSectionLine", {
                                    line: issue.line,
                                  })
                                : t("researchFlow.handoffs.jumpToSection")}
                            </Button>
                          )}
                          {issueFactCodes.map((code) => (
                            <Button
                              key={code}
                              type="button"
                              size="sm"
                              variant="outline"
                              data-testid={`lint-open-fact-${code}`}
                              className="h-6 px-2 text-[11px]"
                              onClick={() =>
                                navigateToProjectTarget({
                                  tab: "results",
                                  factCode: code,
                                })
                              }
                            >
                              {t("researchFlow.handoffs.openFactInResults", { code })}
                            </Button>
                          ))}
                          {isFactIssue && issueFactCodes.length === 0 && (
                            <Button
                              type="button"
                              size="sm"
                              variant="outline"
                              data-testid={`lint-open-results-${issue.code}`}
                              className="h-6 px-2 text-[11px]"
                              onClick={() => navigateToProjectTarget({ tab: "results" })}
                            >
                              {t("researchFlow.handoffs.openResultsLedger")}
                            </Button>
                          )}
                          {isCharterOrVenueIssue && (
                            <Button
                              type="button"
                              size="sm"
                              variant="outline"
                              data-testid={`lint-open-charter-${issue.code}`}
                              className="h-6 px-2 text-[11px]"
                              onClick={() => navigateToProjectTarget({ tab: "scout" })}
                            >
                              {t("researchFlow.handoffs.openCharterInScout")}
                            </Button>
                          )}
                        </div>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </CardContent>
        </Card>
      )}

      {/* Isolated Claim & Citation Audit Ledger */}
      <Card data-testid="claim-audits-card">
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
          <div>
            <CardTitle className="flex items-center gap-2 text-sm">
              <ShieldCheck className="size-4 text-primary" />
              {t("researchWorkbench.manuscript.auditsTitle")} ({audits.length})
            </CardTitle>
            <CardDescription className="text-xs">
              {t("researchWorkbench.manuscript.auditsDesc")}
              {lastAuditRun && (
                <span className="ml-2 font-medium text-foreground">
                  ({t("researchWorkbench.manuscript.deltaStats", {
                    extracted: lastAuditRun.extractedClaimsCount,
                    delta: lastAuditRun.deltaClaimsCount,
                    skipped: lastAuditRun.skippedClaimsCount,
                  })})
                </span>
              )}
            </CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            {(
              ["supported", "overclaimed", "unsupported", "contradicted", "unverified"] as const
            ).map((st) => (
              <Badge
                key={st}
                data-testid={`audit-count-${st}`}
                className={cn("text-[10px]", verdictBadgeClass(st))}
              >
                {t(`researchWorkbench.manuscript.verdicts.${st}`)}: {verdictCounts[st]}
              </Badge>
            ))}
          </div>
        </CardHeader>
        <CardContent>
          {audits.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              {t("researchWorkbench.manuscript.noAudits")}
            </p>
          ) : (
            <div className="space-y-2.5" data-testid="claim-audits-list">
              {audits.map((audit) => {
                const auditSection =
                  (audit.sectionId
                    ? sections.find((s) => s.id === audit.sectionId)
                    : null) ??
                  sections.find((s) => s.draftMd.includes(`[claim:${audit.claimCode}]`)) ??
                  null;
                const auditFactCodes = extractReferencedFactCodes(
                  audit.claimText,
                  audit.evidenceLinks,
                  audit.auditorNote,
                );
                const showCharterOrEvidenceLink =
                  audit.auditStatus === "unsupported" ||
                  audit.auditStatus === "overclaimed" ||
                  audit.auditStatus === "contradicted" ||
                  /charter|evidence|prisma|scope|venue/i.test(audit.auditorNote ?? "");

                return (
                  <div
                    key={audit.id}
                    data-testid={`claim-audit-${audit.claimCode}`}
                    className="space-y-1.5 rounded-lg border border-border p-3 text-xs"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <Badge className="bg-muted font-mono text-[11px]">
                          {audit.claimCode}
                        </Badge>
                        <Badge
                          data-testid={`claim-verdict-${audit.claimCode}`}
                          className={cn("text-[11px]", verdictBadgeClass(audit.auditStatus))}
                        >
                          {t(`researchWorkbench.manuscript.verdicts.${audit.auditStatus}`)}
                        </Badge>
                      </div>
                      <span
                        title={audit.claimHash}
                        className="font-mono text-[10px] text-muted-foreground"
                      >
                        SHA-256: {audit.claimHash.slice(0, 10)}
                      </span>
                    </div>
                    <p className="font-medium text-foreground">{audit.claimText}</p>
                    {audit.auditorNote && (
                      <p className="text-muted-foreground">{audit.auditorNote}</p>
                    )}
                    {Array.isArray(audit.evidenceLinks) && audit.evidenceLinks.length > 0 && (
                      <div className="flex flex-wrap gap-1 pt-0.5">
                        {audit.evidenceLinks.map((link, idx) => (
                          <Badge key={idx} className="bg-muted/60 font-mono text-[10px]">
                            {typeof link === "string" ? link : JSON.stringify(link)}
                          </Badge>
                        ))}
                      </div>
                    )}
                    {(auditSection ||
                      auditFactCodes.length > 0 ||
                      showCharterOrEvidenceLink) && (
                      <div className="flex flex-wrap items-center gap-1.5 pt-1">
                        {auditSection && (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            data-testid={`claim-locate-${audit.claimCode}`}
                            className="h-6 px-2 text-[11px]"
                            onClick={() =>
                              jumpToManuscriptLocation(auditSection, {
                                token: `[claim:${audit.claimCode}]`,
                              })
                            }
                          >
                            {t("researchFlow.handoffs.locateClaimInDraft")}
                          </Button>
                        )}
                        {auditFactCodes.map((code) => (
                          <Button
                            key={code}
                            type="button"
                            size="sm"
                            variant="outline"
                            data-testid={`claim-open-fact-${audit.claimCode}-${code}`}
                            className="h-6 px-2 text-[11px]"
                            onClick={() =>
                              navigateToProjectTarget({
                                tab: "results",
                                factCode: code,
                              })
                            }
                          >
                            {t("researchFlow.handoffs.openFactInResults", { code })}
                          </Button>
                        ))}
                        {showCharterOrEvidenceLink && (
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            data-testid={`claim-open-scout-${audit.claimCode}`}
                            className="h-6 px-2 text-[11px]"
                            onClick={() => navigateToProjectTarget({ tab: "scout" })}
                          >
                            {t("researchFlow.handoffs.openCharterInScout")}
                          </Button>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      <ConfirmModal
        isOpen={Boolean(deleteTarget)}
        title={t("common.delete")}
        description={t("researchWorkbench.manuscript.deleteConfirm", {
          title: deleteTarget?.title ?? "",
          defaultValue: i18n.language.startsWith("zh")
            ? `确定删除手稿章节「${deleteTarget?.title ?? ""}」吗？该操作不可撤销。`
            : `Delete manuscript section "${deleteTarget?.title ?? ""}"? This action cannot be undone.`,
        })}
        isPending={deleteSectionMutation.isPending}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) {
            deleteSectionMutation.mutate(deleteTarget.id);
          }
        }}
      />

      <ConfirmModal
        isOpen={Boolean(pendingSwitch)}
        variant="default"
        title={t("researchWorkbench.manuscript.discardConfirmTitle", {
          defaultValue: i18n.language.startsWith("zh")
            ? "放弃未保存的手稿修改？"
            : "Discard unsaved section changes?",
        })}
        description={t("researchWorkbench.manuscript.discardConfirmDesc", {
          defaultValue: i18n.language.startsWith("zh")
            ? "当前章节存在未保存的编辑内容，切换或新建章节将丢失这些修改。"
            : "You have unsaved edits in the current section. Switching or creating a new section will discard them.",
        })}
        onCancel={() => {
          pendingEditorFocusRef.current = null;
          setPendingSwitch(null);
        }}
        onConfirm={() => {
          const next = pendingSwitch;
          setPendingSwitch(null);
          if (!next) return;
          if (next.kind === "new") {
            performStartNewSection();
          } else {
            performSelectExistingSection(next.section);
          }
        }}
      />
    </div>
  );
}
