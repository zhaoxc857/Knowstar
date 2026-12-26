/**
 * Typed Tauri IPC wrappers for the P1 Research Workbench & Agent commands.
 * Matches `src-tauri/src/research/workbench_commands.rs`.
 */
import { Channel } from "@tauri-apps/api/core";
import {
  AGENT_STREAM_EVENT_NAME,
  dispatchAgentStreamEvent,
  reduceAgentStreamState,
  subscribeAgentStream,
  type AgentLoopLiveEvent,
  type AgentStreamPayload,
  type EpistemicMode,
  type LiveAgentStreamState,
  type LiveToolCallItem,
} from "@/lib/agentIpc";
import {
  invokeCommand as invoke,
  type AcademicVenue,
  type ArtifactDetail,
  type TaskEvent,
  type TaskView,
} from "@/lib/ipc";

export {
  AGENT_STREAM_EVENT_NAME,
  dispatchAgentStreamEvent,
  reduceAgentStreamState,
  subscribeAgentStream,
};
export type {
  AgentLoopLiveEvent,
  AgentStreamPayload,
  EpistemicMode,
  LiveAgentStreamState,
  LiveToolCallItem,
};

// ============================================================================
// Enums & Domain Types
// ============================================================================

export type CharterStatus = "draft" | "locked";
export type ScreeningStage = "candidate" | "ta_in" | "ta_out" | "ft_in" | "ft_out";
export type ResultFactStatus = "observed" | "null" | "pending";
export type ManuscriptSectionStatus = "outline" | "draft" | "audited" | "locked";
export type ClaimAuditStatus =
  | "unverified"
  | "supported"
  | "overclaimed"
  | "unsupported"
  | "contradicted";
export type LintSeverity = "error" | "warning" | "info";
export type DatasetRole = "primary" | "benchmark" | "synthetic" | "evaluation";
export type DatasetSpecStatus = "draft" | "validated" | "frozen";
export type ExperimentPlanStatus = "planned" | "running" | "analyzed" | "verified";

export interface EpistemicViolation {
  code: string;
  severity: LintSeverity;
  token?: string | null;
  raw?: string | null;
  line?: number | null;
  message: string;
  snippet?: string | null;
}

export interface EpistemicValidationReport {
  mode: EpistemicMode;
  passed: boolean;
  errorCount: number;
  warningCount: number;
  infoCount?: number;
  violations: EpistemicViolation[];
  sanitizedText: string;
}

export interface EpistemicValidateInput {
  projectId?: string | null;
  courseId?: string | null;
  mode: EpistemicMode;
  text: string;
  outLang?: string | null;
  observedIdentifiers?: string[];
}

export interface ResearchCharter {
  projectId: string;
  rq: string | null;
  subQuestions: string[];
  scopeIn: string | null;
  scopeOut: string | null;
  screeningCriteria: Record<string, unknown>;
  hypotheses: unknown;
  protocol: Record<string, unknown>;
  targetVenue: string;
  status: CharterStatus;
  epistemicMode?: EpistemicMode;
  updatedAt: number;
}

export interface ResearchCharterUpsertInput {
  projectId: string;
  rq?: string | null;
  subQuestions?: string[];
  scopeIn?: string | null;
  scopeOut?: string | null;
  screeningCriteria?: Record<string, unknown>;
  hypotheses?: unknown;
  protocol?: Record<string, unknown>;
  targetVenue?: string;
  status?: CharterStatus;
  epistemicMode?: EpistemicMode;
}

export interface ResearchScreening {
  id: string;
  projectId: string;
  paperId: string | null;
  externalId: string | null;
  title: string;
  authors: string[];
  year: number | null;
  venue: string | null;
  queryProvenance: string | null;
  stage: ScreeningStage;
  reason: string | null;
  decidedBy: string;
  createdAt: number;
  updatedAt: number;
}

export interface ScreeningDecisionItem {
  screeningId: string;
  stage: ScreeningStage;
  reason?: string | null;
  decidedBy?: string | null;
}

export interface PaperEvidence {
  id: string;
  projectId: string;
  paperId: string;
  problem: string | null;
  method: string | null;
  assumptions: string | null;
  datasets: string | null;
  baselines: string | null;
  metrics: unknown;
  limitations: string | null;
  riskOfBias: string | null;
  verifiedByHuman: boolean;
  updatedAt: number;
}

export interface PaperEvidenceUpsertInput {
  id?: string | null;
  projectId: string;
  paperId: string;
  problem?: string | null;
  method?: string | null;
  assumptions?: string | null;
  datasets?: string | null;
  baselines?: string | null;
  metrics?: unknown;
  limitations?: string | null;
  riskOfBias?: string | null;
  verifiedByHuman?: boolean;
}

export interface ResultFact {
  id: string;
  projectId: string;
  factCode: string;
  metric: string;
  value: string;
  uncertainty: string | null;
  unit: string | null;
  condition: string | null;
  sourceFile: string | null;
  locator: string | null;
  sha256: string | null;
  status: ResultFactStatus;
  createdAt: number;
  updatedAt: number;
}

export interface ResultFactUpsertInput {
  id?: string | null;
  projectId: string;
  factCode?: string | null;
  metric: string;
  value: string;
  uncertainty?: string | null;
  unit?: string | null;
  condition?: string | null;
  sourceFile?: string | null;
  locator?: string | null;
  sha256?: string | null;
  status?: ResultFactStatus;
}

export interface ResultFactImportReport {
  projectId: string;
  sourceFile: string;
  sha256: string;
  importedCount: number;
  facts: ResultFact[];
}

export interface ManuscriptSection {
  id: string;
  projectId: string;
  parentId: string | null;
  ord: number;
  slug: string;
  title: string;
  outline: unknown;
  draftMd: string;
  glossary: Record<string, string>;
  version: number;
  status: ManuscriptSectionStatus;
  updatedAt: number;
}

export interface ManuscriptSectionUpsertInput {
  expectedVersion?: number;
  id?: string | null;
  projectId: string;
  parentId?: string | null;
  ord?: number;
  slug: string;
  title: string;
  outline?: unknown;
  draftMd?: string;
  glossary?: Record<string, string>;
  status?: ManuscriptSectionStatus;
}

export interface LintIssue {
  severity: LintSeverity;
  code: string;
  sectionId: string | null;
  sectionTitle: string | null;
  line: number | null;
  message: string;
  snippet: string | null;
}

export interface ManuscriptLintReport {
  projectId: string;
  targetVenue: string;
  sectionCount: number;
  errorCount: number;
  warningCount: number;
  infoCount: number;
  issues: LintIssue[];
}

export interface ClaimAudit {
  id: string;
  projectId: string;
  sectionId: string | null;
  claimCode: string;
  claimText: string;
  claimHash: string;
  evidenceLinks: unknown;
  auditStatus: ClaimAuditStatus;
  auditorNote: string | null;
  reviewItems: unknown;
  updatedAt: number;
}

export interface AgentToolTraceEntry {
  turn: number;
  callId: string;
  toolName: string;
  argumentsPreview: string;
  isError: boolean;
  denied: boolean;
  outputPreview: string;
}

export interface AgentLoopOutcome {
  agentId: string;
  text: string;
  finalText: string;
  stopReason: string;
  turnsUsed: number;
  toolCallsUsed: number;
  deniedToolCalls: number;
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  costCny: number;
  toolTrace: AgentToolTraceEntry[];
  epistemicReport?: EpistemicValidationReport | null;
}

export interface RunLiteratureScoutInput {
  projectId: string;
  taskGoal?: string | null;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export type WorkbenchTaskStatus = TaskView["status"] | "awaiting_approval";
export type WorkbenchTaskView = Omit<TaskView, "status"> & {
  status: WorkbenchTaskStatus;
};

export interface LiteratureScoutRunResult {
  task: WorkbenchTaskView;
  outcome: AgentLoopOutcome;
  candidates: ResearchScreening[];
}

export interface ApproveScoutCheckpointInput {
  taskId: string;
  projectId: string;
  decisions: ScreeningDecisionItem[];
  note?: string | null;
}

export interface ApproveScoutCheckpointResult {
  task: WorkbenchTaskView;
  updatedScreenings: ResearchScreening[];
  seededEvidence: PaperEvidence[];
}

export interface RunClaimAuditorInput {
  projectId: string;
  sectionIds?: string[] | null;
  forceRecheck?: boolean;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export interface ClaimAuditorRunResult {
  task: WorkbenchTaskView;
  lintReport: ManuscriptLintReport;
  extractedClaimsCount: number;
  skippedClaimsCount: number;
  deltaClaimsCount: number;
  llmCalled: boolean;
  outcome: AgentLoopOutcome | null;
  audits: ClaimAudit[];
}

export interface CompileManuscriptInput {
  projectId: string;
  title?: string | null;
  resolveFacts?: boolean;
  includeGlossary?: boolean;
}

// ============================================================================
// P2 Research Writing & Design Types
// ============================================================================

export interface RunManuscriptDrafterInput {
  projectId: string;
  sectionId: string;
  userFocus?: string | null;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export interface ManuscriptDrafterRunResult {
  task: WorkbenchTaskView;
  outcome: AgentLoopOutcome;
  section: ManuscriptSection;
  lintReport: ManuscriptLintReport;
  unverifiedClaims: ClaimAudit[];
}

export interface PolishInvariantViolation {
  category: string;
  kind: string;
  token: string;
  beforeCount: number;
  afterCount: number;
  message: string;
}

export interface PolishInvariantCounts {
  chunkCitations: number;
  bibCitations: number;
  factMarkers: number;
  claimMarkers: number;
  mathFormulas: number;
  numericTokens: number;
}

export interface PolishInvariantReport {
  passed: boolean;
  beforeCounts: PolishInvariantCounts;
  afterCounts: PolishInvariantCounts;
  violations: PolishInvariantViolation[];
}

export interface PolishManuscriptSectionInput {
  projectId: string;
  sectionId: string;
  targetVenue?: string | null;
  customPrompt?: string | null;
  outLang?: string | null;
}

export interface PolishManuscriptSectionResult {
  applied: boolean;
  retriesUsed: number;
  section: ManuscriptSection;
  originalText: string;
  candidateText: string;
  invariants: PolishInvariantReport;
  violations: PolishInvariantViolation[];
  promptTokens: number;
  completionTokens: number;
  costCny: number;
}

export type DesignAdvisorMode = "scoping" | "red_team";

export interface RunDesignAdvisorInput {
  projectId: string;
  mode: DesignAdvisorMode;
  question?: string | null;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export interface ResearchDatasetSpec {
  id: string;
  projectId: string;
  name: string;
  role: DatasetRole;
  sourceProvenance: string | null;
  schema?: Record<string, unknown> | unknown;
  schemaJson?: string | Record<string, unknown>;
  splitStrategy?: Record<string, unknown> | unknown;
  splitStrategyJson?: string | Record<string, unknown>;
  leakageChecks?: unknown[] | unknown;
  leakageChecksJson?: string | unknown[];
  biasNotes: string | null;
  qualityRubric: string | null;
  sampleSizeTarget: string | null;
  license: string | null;
  status: DatasetSpecStatus;
  createdAt: number;
  updatedAt: number;
}

export interface ResearchDatasetSpecUpsertInput {
  id?: string | null;
  projectId: string;
  name: string;
  role?: DatasetRole;
  sourceProvenance?: string | null;
  schema?: Record<string, unknown> | unknown;
  schemaJson?: string;
  splitStrategy?: Record<string, unknown> | unknown;
  splitStrategyJson?: string;
  leakageChecks?: unknown[] | unknown;
  leakageChecksJson?: string;
  biasNotes?: string | null;
  qualityRubric?: string | null;
  sampleSizeTarget?: string | null;
  license?: string | null;
  status?: DatasetSpecStatus;
}

export interface RunDatasetArchitectInput {
  projectId: string;
  focus?: string | null;
  taskGoal?: string | null;
  datasetName?: string | null;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export interface DatasetArchitectRunResult {
  task: WorkbenchTaskView;
  roleUsed?: string;
  outcome: AgentLoopOutcome;
  specs: ResearchDatasetSpec[];
  epistemicReport?: EpistemicValidationReport | null;
}

export interface ResearchExperimentPlan {
  id: string;
  projectId: string;
  title: string;
  hypothesisRef: string | null;
  baselines?: unknown[] | unknown;
  baselinesJson?: string | unknown[];
  ablations?: unknown[] | unknown;
  ablationsJson?: string | unknown[];
  metrics?: unknown[] | unknown;
  metricsJson?: string | unknown[];
  statisticalTests?: Record<string, unknown> | unknown;
  statisticalTestsJson?: string | Record<string, unknown>;
  boundFactCodes?: string[];
  boundFactCodesJson?: string | string[];
  interpretationMd: string;
  anomalyNotes: string | null;
  status: ExperimentPlanStatus;
  createdAt: number;
  updatedAt: number;
}

export interface ResearchExperimentPlanUpsertInput {
  id?: string | null;
  projectId: string;
  title: string;
  hypothesisRef?: string | null;
  baselines?: unknown[] | unknown;
  baselinesJson?: string;
  ablations?: unknown[] | unknown;
  ablationsJson?: string;
  metrics?: unknown[] | unknown;
  metricsJson?: string;
  statisticalTests?: Record<string, unknown> | unknown;
  statisticalTestsJson?: string;
  boundFactCodes?: string[];
  boundFactCodesJson?: string;
  interpretationMd?: string;
  anomalyNotes?: string | null;
  status?: ExperimentPlanStatus;
}

export interface RunExperimentAnalystInput {
  projectId: string;
  planId?: string | null;
  focus?: string | null;
  taskGoal?: string | null;
  customPrompt?: string | null;
  epistemicMode?: EpistemicMode | null;
  outLang?: string | null;
  maxTurns?: number | null;
  maxToolCalls?: number | null;
}

export interface ExperimentAnalystRunResult {
  task: WorkbenchTaskView;
  roleUsed?: string;
  outcome: AgentLoopOutcome;
  plans: ResearchExperimentPlan[];
  epistemicReport?: EpistemicValidationReport | null;
}

export interface DesignAdvisorRunResult {
  task: WorkbenchTaskView;
  mode: DesignAdvisorMode;
  roleUsed: string;
  outcome: AgentLoopOutcome;
  charter: ResearchCharter | null;
  charterLocked: boolean;
  patchApplied: boolean;
  proposedPatch: unknown;
}

export function normalizeAcademicVenue(raw: string | null | undefined): AcademicVenue {
  const lower = (raw ?? "").trim().toLowerCase();
  if (lower === "neurips" || lower === "iclr" || lower === "acl" || lower === "ieee") {
    return lower;
  }
  return "generic";
}

// ============================================================================
// Typed IPC Client
// ============================================================================

export const researchWorkbenchApi = {
  // Charter
  charterGet: (projectId: string) =>
    invoke<ResearchCharter | null>("research_charter_get", { projectId }),
  charterUpsert: (input: ResearchCharterUpsertInput) =>
    invoke<ResearchCharter>("research_charter_upsert", { input }),

  // Screening & Literature Scout
  screeningList: (projectId: string, stage?: ScreeningStage | null) =>
    invoke<ResearchScreening[]>("research_screening_list", {
      input: { projectId, ...(stage ? { stage } : {}) },
    }),
  screeningDecide: (projectId: string, decisions: ScreeningDecisionItem[]) =>
    invoke<ResearchScreening[]>("research_screening_decide", {
      input: { projectId, decisions },
    }),
  runLiteratureScout: (
    input: RunLiteratureScoutInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<LiteratureScoutRunResult>("research_run_literature_scout", {
      input,
      onEvent: channel,
    });
  },
  approveScoutCheckpoint: (
    input: ApproveScoutCheckpointInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<ApproveScoutCheckpointResult>("research_approve_scout_checkpoint", {
      input,
      onEvent: channel,
    });
  },

  // Evidence Matrix
  evidenceList: (projectId: string) =>
    invoke<PaperEvidence[]>("research_evidence_list", { projectId }),
  evidenceUpsert: (input: PaperEvidenceUpsertInput) =>
    invoke<PaperEvidence>("research_evidence_upsert", { input }),

  // Result Facts
  resultFactsList: (projectId: string) =>
    invoke<ResultFact[]>("research_result_facts_list", { projectId }),
  resultFactsUpsert: (input: ResultFactUpsertInput) =>
    invoke<ResultFact>("research_result_facts_upsert", { input }),
  resultFactsImportFile: (projectId: string, filePath: string) =>
    invoke<ResultFactImportReport>("research_result_facts_import_file", {
      input: { projectId, filePath },
    }),
  resultFactsImportText: (
    projectId: string,
    format: "csv" | "tsv" | "json" | "auto",
    text: string,
    sourceFile?: string | null,
  ) =>
    invoke<ResultFactImportReport>("research_result_facts_import_text", {
      input: { projectId, format, text, ...(sourceFile ? { sourceFile } : {}) },
    }),

  // Manuscript & Claim Audit
  manuscriptList: (projectId: string) =>
    invoke<ManuscriptSection[]>("research_manuscript_list", { projectId }),
  manuscriptUpsert: (input: ManuscriptSectionUpsertInput) =>
    invoke<ManuscriptSection>("research_manuscript_upsert", { input }),
  manuscriptDelete: (projectId: string, sectionId: string) =>
    invoke<{ deleted: boolean }>("research_manuscript_delete", { projectId, sectionId }),
  manuscriptLint: (projectId: string) =>
    invoke<ManuscriptLintReport>("research_manuscript_lint", { projectId }),
  claimAuditsList: (projectId: string, sectionId?: string | null) =>
    invoke<ClaimAudit[]>("research_claim_audits_list", {
      input: { projectId, ...(sectionId ? { sectionId } : {}) },
    }),
  runClaimAuditor: (
    input: RunClaimAuditorInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<ClaimAuditorRunResult>("research_run_claim_auditor", {
      input,
      onEvent: channel,
    });
  },
  manuscriptCompileArtifact: (input: CompileManuscriptInput) =>
    invoke<ArtifactDetail>("research_manuscript_compile_artifact", { input }),

  // P2 Research Writing & Design
  runManuscriptDrafter: (
    input: RunManuscriptDrafterInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<ManuscriptDrafterRunResult>("research_run_manuscript_drafter", {
      input,
      onEvent: channel,
    });
  },
  polishManuscriptSection: (input: PolishManuscriptSectionInput) =>
    invoke<PolishManuscriptSectionResult>("research_polish_manuscript_section", { input }),
  runDesignAdvisor: (
    input: RunDesignAdvisorInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<DesignAdvisorRunResult>("research_run_design_advisor", {
      input,
      onEvent: channel,
    });
  },

  // Stage 3: Dataset Curation Blackboard & Dataset Architect
  datasetSpecsList: (projectId: string) =>
    invoke<ResearchDatasetSpec[]>("research_dataset_specs_list", { projectId }),
  datasetSpecUpsert: (input: ResearchDatasetSpecUpsertInput) =>
    invoke<ResearchDatasetSpec>("research_dataset_spec_upsert", { input }),
  datasetSpecDelete: (projectId: string, id: string) =>
    invoke<boolean | { deleted: boolean }>("research_dataset_spec_delete", {
      projectId,
      id,
    }),
  datasetSpecFreeze: (projectId: string, id: string) =>
    invoke<ResearchDatasetSpec>("research_dataset_spec_freeze", {
      projectId,
      id,
    }),
  datasetSpecUnfreeze: (projectId: string, id: string) =>
    invoke<ResearchDatasetSpec>("research_dataset_spec_unfreeze", {
      projectId,
      id,
    }),
  runDatasetArchitect: (
    input: RunDatasetArchitectInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<DatasetArchitectRunResult>("research_run_dataset_architect", {
      input,
      onEvent: channel,
    });
  },

  // Stage 4: Experiment Matrix Blackboard & Experiment Analyst
  experimentPlansList: (projectId: string) =>
    invoke<ResearchExperimentPlan[]>("research_experiment_plans_list", { projectId }),
  experimentPlanUpsert: (input: ResearchExperimentPlanUpsertInput) =>
    invoke<ResearchExperimentPlan>("research_experiment_plan_upsert", { input }),
  experimentPlanDelete: (projectId: string, id: string) =>
    invoke<boolean | { deleted: boolean }>("research_experiment_plan_delete", {
      projectId,
      id,
    }),
  runExperimentAnalyst: (
    input: RunExperimentAnalystInput,
    onEvent?: (ev: TaskEvent) => void,
  ) => {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent ?? (() => {});
    return invoke<ExperimentAnalystRunResult>("research_run_experiment_analyst", {
      input,
      onEvent: channel,
    });
  },

  // Dual-Track Epistemic Guard Validator
  validateEpistemic: (input: EpistemicValidateInput) =>
    invoke<EpistemicValidationReport>("research_validate_epistemic", { input }),
};
