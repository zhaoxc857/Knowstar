import type { QueryClient } from "@tanstack/react-query";
import type { TaskStatus } from "@/lib/ipc";

export const RESEARCH_SKILL_PREFIX = "ks.research." as const;

export const RESEARCH_SKILL_IDS = [
  "ks.research.quick-card",
  "ks.research.three-pass",
  "ks.research.bilingual-digest",
  "ks.research.compare-matrix",
  "ks.research.literature-review",
  "ks.research.peer-review",
  "ks.research.repro-checklist",
  "ks.research.idea-spark",
] as const;

export type ResearchSkillId = (typeof RESEARCH_SKILL_IDS)[number];

export const RESEARCH_AGENT_IDS = [
  "literature-scout",
  "claim-citation-auditor",
  "manuscript-drafter",
  "research-design-advisor",
  "dataset-architect",
  "experiment-analyst",
] as const;

export type ResearchAgentId = (typeof RESEARCH_AGENT_IDS)[number];

export type ResearchProjectTabId =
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

export const RESEARCH_DEEP_LINK_KEYS = [
  "paperId",
  "artifact",
  "fact",
  "section",
  "claim",
  "line",
] as const;

export interface ResearchTaskSyncContext {
  skillId: string | null | undefined;
  status?: TaskStatus | string | null;
  scopeKind?: string | null;
  scopeId?: string | null;
  artifactId?: string | null;
}

export interface ResearchPaperMutationSyncOptions {
  paperId?: string | null;
  materialId?: string | null;
  projectId?: string | null;
  includeMaterials?: boolean;
  includeNotes?: boolean;
  deleted?: boolean;
}

export interface ResearchImportMutationSyncOptions {
  projectId?: string | null;
  includeMaterials?: boolean;
  includeNotes?: boolean;
}

export interface ResearchProjectMutationSyncOptions {
  projectId?: string | null;
  membershipChanged?: boolean;
  deleted?: boolean;
}

export interface ResearchNotesMutationSyncOptions {
  paperId: string;
  materialId?: string | null;
}

export interface ResearchCitationGraphSyncOptions {
  projectId?: string | null;
  paperId?: string | null;
  paperAddedOrIngested?: boolean;
  includeMaterials?: boolean;
}

export type ResearchBlackboardMutationKind =
  | "charter"
  | "screening"
  | "screening_checkpoint"
  | "evidence"
  | "dataset"
  | "facts"
  | "experiment"
  | "manuscript_section"
  | "manuscript_polish"
  | "manuscript_compile";

export interface ResearchProjectDeepLinkTarget {
  tab: ResearchProjectTabId;
  paperId?: string | null;
  artifact?: string | null;
  artifactId?: string | null;
  fact?: string | null;
  factCode?: string | null;
  section?: string | null;
  sectionId?: string | null;
  claim?: string | null;
  claimCode?: string | null;
  line?: number | string | null;
}

const RESEARCH_AGENT_ID_SET: ReadonlySet<string> = new Set<string>(RESEARCH_AGENT_IDS);

export function isResearchAgentId(id: string | null | undefined): id is ResearchAgentId {
  return typeof id === "string" && RESEARCH_AGENT_ID_SET.has(id);
}

export function isResearchSkillId(id: string | null | undefined): id is string {
  return typeof id === "string" && id.startsWith(RESEARCH_SKILL_PREFIX);
}

export function isResearchSkillOrAgentId(id: string | null | undefined): id is string {
  return isResearchSkillId(id) || isResearchAgentId(id);
}

export function isResearchTaskActionableStatus(
  skillOrAgentId: string | null | undefined,
  status: string | null | undefined,
): boolean {
  if (!isResearchSkillOrAgentId(skillOrAgentId) || typeof status !== "string") {
    return false;
  }
  if (status === "completed") {
    return true;
  }
  return skillOrAgentId === "literature-scout" && status === "awaiting_approval";
}

async function invalidateUniqueQueryKeys(
  queryClient: QueryClient,
  keys: ReadonlyArray<readonly unknown[]>,
): Promise<void> {
  const seen = new Set<string>();
  const tasks: Array<Promise<void>> = [];
  for (const key of keys) {
    const serialized = JSON.stringify(key);
    if (seen.has(serialized)) continue;
    seen.add(serialized);
    tasks.push(queryClient.invalidateQueries({ queryKey: [...key] }));
  }
  await Promise.all(tasks);
}

export async function invalidateResearchTaskOutput(
  queryClient: QueryClient,
  ctx: ResearchTaskSyncContext,
): Promise<void> {
  const id = ctx.skillId;
  if (!isResearchSkillOrAgentId(id)) {
    return;
  }
  if (ctx.status !== undefined && ctx.status !== null) {
    if (!isResearchTaskActionableStatus(id, ctx.status)) {
      return;
    }
  }

  const projectId =
    ctx.scopeKind === "research_project" && ctx.scopeId?.trim() ? ctx.scopeId.trim() : null;

  if (isResearchSkillId(id)) {
    const keys: Array<readonly unknown[]> = [
      ["researchArtifacts"],
      ["artifacts"],
      ["artifact"],
      ["researchPapers"],
      ["researchPaper"],
      ["researchPaperByMaterial"],
      ["researchProjects"],
      ["synthesisBibPreview"],
      ["homeDashboardSummary"],
      ["usageSummary"],
      ["providerBalance"],
    ];
    if (ctx.artifactId?.trim()) {
      keys.push(["artifact", ctx.artifactId.trim()]);
    }
    if (ctx.scopeKind === "paper" && ctx.scopeId?.trim()) {
      keys.push(["researchPaper", ctx.scopeId.trim()]);
    }
    await invalidateUniqueQueryKeys(queryClient, keys);
    return;
  }

  const scopedKey = (prefix: string): readonly unknown[] =>
    projectId ? [prefix, projectId] : [prefix];

  const keys: Array<readonly unknown[]> = [
    ["homeDashboardSummary"],
    ["usageSummary"],
    ["providerBalance"],
  ];

  switch (id as ResearchAgentId) {
    case "literature-scout":
      keys.push(
        scopedKey("researchScreening"),
        scopedKey("researchScoutTasks"),
        scopedKey("researchEvidence"),
        ["researchPapers"],
        ["researchPaper"],
        ["researchProjects"],
        ["citationGraph"],
        ["synthesisBibPreview"],
        ["agentMemories"],
        ["tasks"],
      );
      break;
    case "research-design-advisor":
      keys.push(
        scopedKey("researchCharter"),
        scopedKey("researchManuscriptLint"),
        ["agentMemories"],
      );
      break;
    case "dataset-architect":
      keys.push(scopedKey("researchDatasetSpecs"), ["agentMemories"]);
      break;
    case "experiment-analyst":
      keys.push(
        scopedKey("researchExperimentPlans"),
        scopedKey("researchResultFacts"),
        ["agentMemories"],
      );
      break;
    case "manuscript-drafter":
      keys.push(
        scopedKey("researchManuscript"),
        scopedKey("researchClaimAudits"),
        scopedKey("researchManuscriptLint"),
        ["agentMemories"],
      );
      break;
    case "claim-citation-auditor":
      keys.push(
        scopedKey("researchClaimAudits"),
        scopedKey("researchManuscript"),
        scopedKey("researchManuscriptLint"),
      );
      break;
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchPaperMutation(
  queryClient: QueryClient,
  opts: ResearchPaperMutationSyncOptions = {},
): Promise<void> {
  const paperId = opts.paperId?.trim() || null;
  const materialId = opts.materialId?.trim() || null;
  const projectId = opts.projectId?.trim() || null;

  const keys: Array<readonly unknown[]> = [
    ["researchPapers"],
    paperId ? ["researchPaper", paperId] : ["researchPaper"],
    materialId ? ["researchPaperByMaterial", materialId] : ["researchPaperByMaterial"],
    ["researchProjects"],
    ["citationGraph"],
    ["synthesisBibPreview"],
    projectId ? ["researchManuscriptLint", projectId] : ["researchManuscriptLint"],
    ["homeDashboardSummary"],
  ];

  if (opts.includeMaterials) {
    keys.push(["materials"]);
    keys.push(materialId ? ["material", materialId] : ["material"]);
  }

  if (opts.includeNotes || opts.deleted) {
    keys.push(paperId ? ["paperNotes", paperId] : ["paperNotes"]);
    keys.push(["researchCitationsExport"]);
  }

  if (opts.deleted) {
    keys.push(
      ["researchArtifacts"],
      projectId ? ["researchEvidence", projectId] : ["researchEvidence"],
      projectId ? ["researchScreening", projectId] : ["researchScreening"],
    );
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchImportMutation(
  queryClient: QueryClient,
  opts: ResearchImportMutationSyncOptions = {},
): Promise<void> {
  const projectId = opts.projectId?.trim() || null;
  const includeMaterials = opts.includeMaterials ?? true;
  const includeNotes = opts.includeNotes ?? true;

  const keys: Array<readonly unknown[]> = [
    ["researchPapers"],
    ["researchPaper"],
    ["researchPaperByMaterial"],
    ["researchProjects"],
    ["citationGraph"],
    ["synthesisBibPreview"],
    ["researchArtifacts"],
    projectId ? ["researchManuscriptLint", projectId] : ["researchManuscriptLint"],
    ["homeDashboardSummary"],
  ];

  if (includeMaterials) {
    keys.push(["materials"], ["material"]);
  }
  if (includeNotes) {
    keys.push(["paperNotes"], ["researchCitationsExport"]);
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchProjectMutation(
  queryClient: QueryClient,
  opts: ResearchProjectMutationSyncOptions = {},
): Promise<void> {
  const projectId = opts.projectId?.trim() || null;
  const keys: Array<readonly unknown[]> = [["researchProjects"], ["homeDashboardSummary"]];

  if (opts.membershipChanged || opts.deleted) {
    keys.push(
      ["researchPapers"],
      ["researchPaper"],
      ["citationGraph"],
      ["synthesisBibPreview"],
      ["researchArtifacts"],
      projectId ? ["researchManuscriptLint", projectId] : ["researchManuscriptLint"],
    );
  }

  if (opts.deleted) {
    const scoped = (prefix: string): readonly unknown[] =>
      projectId ? [prefix, projectId] : [prefix];
    keys.push(
      scoped("researchCharter"),
      scoped("researchScreening"),
      scoped("researchScoutTasks"),
      scoped("researchEvidence"),
      scoped("researchDatasetSpecs"),
      scoped("researchResultFacts"),
      scoped("researchExperimentPlans"),
      scoped("researchManuscript"),
      scoped("researchClaimAudits"),
    );
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchNotesMutation(
  queryClient: QueryClient,
  opts: ResearchNotesMutationSyncOptions,
): Promise<void> {
  const paperId = opts.paperId.trim();
  const materialId = opts.materialId?.trim() || null;
  const keys: Array<readonly unknown[]> = [
    paperId ? ["paperNotes", paperId] : ["paperNotes"],
    ["researchPapers"],
    paperId ? ["researchPaper", paperId] : ["researchPaper"],
    materialId ? ["researchPaperByMaterial", materialId] : ["researchPaperByMaterial"],
    ["synthesisBibPreview"],
    ["researchCitationsExport"],
  ];
  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchCitationGraphMutation(
  queryClient: QueryClient,
  opts: ResearchCitationGraphSyncOptions = {},
): Promise<void> {
  const projectId = opts.projectId?.trim() || null;
  const paperId = opts.paperId?.trim() || null;
  const keys: Array<readonly unknown[]> = [["citationGraph"]];

  if (opts.paperAddedOrIngested) {
    keys.push(
      ["researchPapers"],
      paperId ? ["researchPaper", paperId] : ["researchPaper"],
      ["researchPaperByMaterial"],
      ["researchProjects"],
      ["synthesisBibPreview"],
      projectId ? ["researchManuscriptLint", projectId] : ["researchManuscriptLint"],
      ["homeDashboardSummary"],
    );
  }
  if (opts.includeMaterials) {
    keys.push(["materials"], ["material"]);
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export async function invalidateResearchBlackboardMutation(
  queryClient: QueryClient,
  projectId: string,
  kind: ResearchBlackboardMutationKind,
): Promise<void> {
  const pid = projectId.trim();
  const scoped = (prefix: string): readonly unknown[] => (pid ? [prefix, pid] : [prefix]);
  const keys: Array<readonly unknown[]> = [];

  switch (kind) {
    case "charter":
      keys.push(scoped("researchCharter"), scoped("researchManuscriptLint"));
      break;
    case "screening":
      keys.push(scoped("researchScreening"), scoped("researchScoutTasks"), ["tasks"]);
      break;
    case "screening_checkpoint":
      keys.push(
        scoped("researchScreening"),
        scoped("researchScoutTasks"),
        scoped("researchEvidence"),
        ["researchPapers"],
        ["researchPaper"],
        ["researchProjects"],
        ["citationGraph"],
        ["synthesisBibPreview"],
        scoped("researchManuscriptLint"),
        ["tasks"],
        ["homeDashboardSummary"],
      );
      break;
    case "evidence":
      keys.push(scoped("researchEvidence"), scoped("researchManuscriptLint"));
      break;
    case "dataset":
      keys.push(scoped("researchDatasetSpecs"));
      break;
    case "facts":
      keys.push(
        scoped("researchResultFacts"),
        scoped("researchExperimentPlans"),
        scoped("researchManuscriptLint"),
      );
      break;
    case "experiment":
      keys.push(scoped("researchExperimentPlans"));
      break;
    case "manuscript_section":
      keys.push(
        scoped("researchManuscript"),
        scoped("researchClaimAudits"),
        scoped("researchManuscriptLint"),
      );
      break;
    case "manuscript_polish":
      keys.push(
        scoped("researchManuscript"),
        scoped("researchClaimAudits"),
        scoped("researchManuscriptLint"),
        ["usageSummary"],
        ["providerBalance"],
      );
      break;
    case "manuscript_compile":
      keys.push(["researchArtifacts"], ["artifacts"], ["artifact"], ["homeDashboardSummary"]);
      break;
  }

  await invalidateUniqueQueryKeys(queryClient, keys);
}

export function invalidateResearchCharterMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "charter");
}

export function invalidateResearchScoutMutation(
  queryClient: QueryClient,
  projectId: string,
  opts: { checkpointApproved?: boolean } = {},
): Promise<void> {
  return invalidateResearchBlackboardMutation(
    queryClient,
    projectId,
    opts.checkpointApproved ? "screening_checkpoint" : "screening",
  );
}

export function invalidateResearchEvidenceMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "evidence");
}

export function invalidateResearchDatasetMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "dataset");
}

export function invalidateResearchResultsMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "facts");
}

export function invalidateResearchExperimentMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "experiment");
}

export function invalidateResearchManuscriptSectionMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "manuscript_section");
}

export function invalidateResearchManuscriptPolishMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "manuscript_polish");
}

export function invalidateResearchManuscriptCompileMutation(
  queryClient: QueryClient,
  projectId: string,
): Promise<void> {
  return invalidateResearchBlackboardMutation(queryClient, projectId, "manuscript_compile");
}

export function buildResearchProjectSearchParams(
  prevOrTarget: URLSearchParams | string | ResearchProjectDeepLinkTarget,
  maybeTarget?: ResearchProjectDeepLinkTarget,
): URLSearchParams {
  const hasBase =
    prevOrTarget instanceof URLSearchParams || typeof prevOrTarget === "string";
  const next = hasBase ? new URLSearchParams(prevOrTarget) : new URLSearchParams();
  const target = hasBase ? maybeTarget : prevOrTarget;

  for (const key of RESEARCH_DEEP_LINK_KEYS) {
    next.delete(key);
  }

  if (!target) {
    return next;
  }

  next.set("tab", target.tab);

  const paperId = target.paperId?.trim();
  if (paperId) {
    next.set("paperId", paperId);
  }

  const artifact = (target.artifact ?? target.artifactId)?.trim();
  if (artifact) {
    next.set("artifact", artifact);
  }

  const fact = (target.fact ?? target.factCode)?.trim();
  if (fact) {
    next.set("fact", fact);
  }

  const section = (target.section ?? target.sectionId)?.trim();
  if (section) {
    next.set("section", section);
  }

  const claim = (target.claim ?? target.claimCode)?.trim();
  if (claim) {
    next.set("claim", claim);
  }

  if (target.line !== undefined && target.line !== null) {
    const parsedLine =
      typeof target.line === "number" ? target.line : Number.parseInt(String(target.line), 10);
    if (Number.isFinite(parsedLine) && parsedLine >= 1) {
      next.set("line", String(Math.floor(parsedLine)));
    }
  }

  return next;
}

export function buildResearchProjectUrl(
  projectId: string,
  target: ResearchProjectDeepLinkTarget,
  baseSearch?: URLSearchParams | string,
): string {
  const params =
    baseSearch !== undefined
      ? buildResearchProjectSearchParams(baseSearch, target)
      : buildResearchProjectSearchParams(target);
  return `/research/${encodeURIComponent(projectId)}?${params.toString()}`;
}
