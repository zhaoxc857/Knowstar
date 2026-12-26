import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  AcademicVenue,
  ArtifactSummary,
  PaperView,
  ResearchProjectView,
} from "@/lib/ipc";
import { invalidateResearchResultsMutation } from "@/lib/researchCacheSync";
import type {
  ClaimAudit,
  EpistemicValidationReport,
  ManuscriptLintReport,
  ManuscriptSection,
  PaperEvidence,
  ResearchCharter,
  ResearchDatasetSpec,
  ResearchExperimentPlan,
  ResearchScreening,
  ResultFact,
  ScreeningStage,
  WorkbenchTaskView,
} from "@/lib/researchWorkbenchIpc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { ResearchProjectPage } from "./ResearchProjectPage";
import { WorkbenchDatasetPanel } from "./WorkbenchDatasetPanel";
import { WorkbenchExperimentPanel } from "./WorkbenchExperimentPanel";
import { WorkbenchManuscriptPanel } from "./WorkbenchManuscriptPanel";
import { WorkbenchResultsPanel } from "./WorkbenchResultsPanel";
import { WorkbenchScoutPanel } from "./WorkbenchScoutPanel";

const PROJECT_ID = "proj_wb_1";

const SAMPLE_PAPER: PaperView = {
  id: "paper_1",
  title: "FlashAttention-3: Fast Attention",
  authors: ["Jay Shah", "Tri Dao"],
  abstractText: "Fast attention kernel.",
  year: 2024,
  venue: "NeurIPS",
  doi: "10.48550/arxiv.2407.08608",
  arxivId: "2407.08608",
  openalexId: null,
  s2Id: null,
  url: null,
  pdfUrl: null,
  isOpenAccess: true,
  citationCount: 420,
  referenceCount: 45,
  bibtexRaw: null,
  materialId: null,
  materialParseStatus: null,
  readStatus: "unread",
  rating: 0,
  tags: [],
  tldrJson: null,
  reproChecklistJson: null,
  sourceProvider: "openalex",
  projectIds: [PROJECT_ID],
  projectRoles: { [PROJECT_ID]: "core" },
  noteCount: 0,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

const AWAITING_SCOUT_TASK: WorkbenchTaskView = {
  id: "task_scout_1",
  kind: "agent",
  skillId: "literature-scout",
  scopeKind: "research_project",
  scopeId: PROJECT_ID,
  title: "Literature Scout · Attention Study",
  status: "awaiting_approval",
  totalSteps: 2,
  completedSteps: 1,
  progressPct: 50,
  actualPromptTokens: 400,
  actualCompletionTokens: 120,
  actualCostCny: 0.01,
  errorCode: null,
  errorMessage: null,
  artifactId: null,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

describe("Research Workbench Panels", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.clearAllMocks();
    await i18n.changeLanguage("en-US");
  });

  it("WorkbenchScoutPanel saves charter, runs Literature Scout HITL checkpoint, and approves PRISMA decisions into Evidence Matrix", async () => {
    await i18n.changeLanguage("en-US");

    let savedCharter: ResearchCharter | null = {
      projectId: PROJECT_ID,
      rq: "Initial RQ",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: [],
      protocol: {},
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };

    let screenings: ResearchScreening[] = [];
    let evidence: PaperEvidence[] = [];
    let tasks: WorkbenchTaskView[] = [];
    const approvedPayloads: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return savedCharter;
      if (cmd === "research_charter_upsert") {
        const { input } = args as { input: Partial<ResearchCharter> };
        savedCharter = { ...savedCharter!, ...input };
        return savedCharter;
      }
      if (cmd === "research_screening_list") return screenings;
      if (cmd === "research_evidence_list") return evidence;
      if (cmd === "task_list") return tasks;
      if (cmd === "research_run_literature_scout") {
        screenings = [
          {
            id: "scr_1",
            projectId: PROJECT_ID,
            paperId: SAMPLE_PAPER.id,
            externalId: "doi:10.48550/arxiv.2407.08608",
            title: "FlashAttention-3: Fast Attention",
            authors: ["Jay Shah", "Tri Dao"],
            year: 2024,
            venue: "NeurIPS",
            queryProvenance: "openalex:flash attention",
            stage: "ta_in",
            reason: "Directly matches kernel latency RQ",
            decidedBy: "agent",
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
          {
            id: "scr_2",
            projectId: PROJECT_ID,
            paperId: null,
            externalId: "doi:10.1000/offtopic",
            title: "Off-topic Vision Paper",
            authors: ["Bob"],
            year: 2021,
            venue: "Workshop",
            queryProvenance: "openalex:flash attention",
            stage: "ta_out",
            reason: "Out of scope",
            decidedBy: "agent",
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
        ];
        tasks = [AWAITING_SCOUT_TASK];
        return {
          task: AWAITING_SCOUT_TASK,
          outcome: {
            agentId: "literature-scout",
            text: "PRISMA Funnel: 2 candidates screened.",
            finalText: "PRISMA Funnel: 2 candidates screened.",
            stopReason: "completed",
            turnsUsed: 3,
            toolCallsUsed: 3,
            deniedToolCalls: 0,
            promptTokens: 400,
            completionTokens: 120,
            totalTokens: 520,
            costCny: 0.01,
            toolTrace: [],
          },
          candidates: screenings,
        };
      }
      if (cmd === "research_approve_scout_checkpoint") {
        const { input } = args as { input: Record<string, unknown> };
        approvedPayloads.push(input);
        screenings = screenings.map((s) =>
          s.id === "scr_1"
            ? { ...s, stage: "ft_in", decidedBy: "human" }
            : { ...s, stage: "ta_out", decidedBy: "human" },
        );
        evidence = [
          {
            id: "ev_1",
            projectId: PROJECT_ID,
            paperId: SAMPLE_PAPER.id,
            problem: "Directly matches kernel latency RQ",
            method: "Asynchronous warp-specialized GEMM",
            assumptions: null,
            datasets: "LongBench",
            baselines: "FlashAttention-2",
            metrics: [],
            limitations: "Hopper GPU only",
            riskOfBias: null,
            verifiedByHuman: false,
            updatedAt: 1700000000000,
          },
        ];
        const completedTask: WorkbenchTaskView = {
          ...AWAITING_SCOUT_TASK,
          status: "completed",
          completedSteps: 2,
          progressPct: 100,
        };
        tasks = [completedTask];
        return {
          task: completedTask,
          updatedScreenings: screenings,
          seededEvidence: evidence,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );

    await screen.findByDisplayValue("Initial RQ");

    // Save charter with updated RQ & ICLR venue
    fireEvent.change(screen.getByTestId("charter-rq-input"), {
      target: { value: "How fast is FlashAttention-3?" },
    });
    fireEvent.change(screen.getByTestId("charter-venue-select"), {
      target: { value: "iclr" },
    });
    fireEvent.click(screen.getByTestId("charter-save-btn"));
    await screen.findByText("Research Charter saved.");
    expect(savedCharter?.targetVenue).toBe("iclr");

    // Trigger Literature Scout -> pauses at HITL checkpoint banner
    fireEvent.click(screen.getByTestId("run-literature-scout-btn"));
    await screen.findByTestId("scout-hitl-banner");
    expect(screen.getByTestId("screening-table")).toHaveTextContent("FlashAttention-3: Fast Attention");

    // Human overrides scr_1 to FT In and approves PRISMA checkpoint
    fireEvent.click(screen.getByTestId("screening-ft-in-scr_1"));
    fireEvent.change(screen.getByTestId("scout-approval-note-input"), {
      target: { value: "Batch 1 approved" },
    });
    fireEvent.click(screen.getByTestId("scout-approve-checkpoint-btn"));

    await waitFor(() => {
      expect(screen.queryByTestId("scout-hitl-banner")).not.toBeInTheDocument();
    });
    expect(approvedPayloads).toHaveLength(1);
    expect(approvedPayloads[0]?.taskId).toBe("task_scout_1");
    expect(screen.getByTestId("evidence-matrix-table")).toHaveTextContent(
      "Asynchronous warp-specialized GEMM",
    );
  });

  it("WorkbenchResultsPanel imports CSV text, displays SHA-256 & {{fact:N###}} tokens, and filters by status", async () => {
    await i18n.changeLanguage("en-US");

    let facts: ResultFact[] = [];
    const sha = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    mockIPC((cmd, args) => {
      if (cmd === "research_result_facts_list") return facts;
      if (cmd === "research_result_facts_import_text") {
        const { input } = args as { input: { text: string; sourceFile?: string } };
        expect(input.text).toContain("Top-1 Accuracy");
        facts = [
          {
            id: "f1",
            projectId: PROJECT_ID,
            factCode: "N001",
            metric: "Top-1 Accuracy",
            value: "94.2",
            uncertainty: "±0.3",
            unit: "%",
            condition: "ImageNet-1K",
            sourceFile: input.sourceFile ?? "eval.csv",
            locator: "row:1",
            sha256: sha,
            status: "observed",
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
          {
            id: "f2",
            projectId: PROJECT_ID,
            factCode: "N002",
            metric: "Throughput",
            value: "TBD",
            uncertainty: null,
            unit: "tok/s",
            condition: "A100-80G",
            sourceFile: input.sourceFile ?? "eval.csv",
            locator: "row:2",
            sha256: sha,
            status: "pending",
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
        ];
        return {
          projectId: PROJECT_ID,
          sourceFile: input.sourceFile ?? "eval.csv",
          sha256: sha,
          importedCount: 2,
          facts,
        };
      }
      return undefined;
    });

    renderWithProviders(<WorkbenchResultsPanel projectId={PROJECT_ID} />);

    // Open paste modal and import CSV
    fireEvent.click(screen.getByTestId("import-facts-paste-btn"));
    fireEvent.change(screen.getByTestId("import-source-name-input"), {
      target: { value: "eval_main.csv" },
    });
    fireEvent.change(screen.getByTestId("import-text-area"), {
      target: {
        value:
          "metric,value,uncertainty,unit,condition,status\nTop-1 Accuracy,94.2,±0.3,%,ImageNet-1K,observed\nThroughput,TBD,,tok/s,A100-80G,pending",
      },
    });
    fireEvent.click(screen.getByTestId("import-text-submit-btn"));

    await screen.findByTestId("results-import-report");
    expect(screen.getByTestId("import-report-sha256")).toHaveTextContent("a1b2c3d4e5f6");
    expect(screen.getByTestId("fact-row-N001")).toHaveTextContent("94.2 ±0.3%");
    expect(screen.getByTestId("copy-fact-N001")).toHaveTextContent("{{fact:N001}}");

    // Status filter: pending hides N001 and keeps N002
    fireEvent.click(screen.getByTestId("facts-filter-pending"));
    expect(screen.queryByTestId("fact-row-N001")).not.toBeInTheDocument();
    expect(screen.getByTestId("fact-row-N002")).toBeInTheDocument();
  });

  it("WorkbenchManuscriptPanel runs deterministic Rust linter, shows Claim Auditor verdict badges, and triggers Venue LaTeX export", async () => {
    await i18n.changeLanguage("en-US");

    const sections: ManuscriptSection[] = [
      {
        id: "sec_1",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "experiments",
        title: "Experiments",
        outline: [],
        draftMd: "[claim:C1] Our method reaches {{fact:N001}} accuracy.",
        glossary: { SFA: "Sparse Flash Attention" },
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
    ];

    const lintReport: ManuscriptLintReport = {
      projectId: PROJECT_ID,
      targetVenue: "iclr",
      sectionCount: 1,
      errorCount: 1,
      warningCount: 1,
      infoCount: 0,
      issues: [
        {
          severity: "error",
          code: "broken_cite_chunk",
          sectionId: "sec_1",
          sectionTitle: "Experiments",
          line: 1,
          message: "Chunk 'missing_1' not found",
          snippet: "[[cite:missing_1|p.2]]",
        },
        {
          severity: "warning",
          code: "venue_checklist_ethics",
          sectionId: null,
          sectionTitle: null,
          line: null,
          message: "ICLR submissions recommend an Ethics Statement section",
          snippet: null,
        },
      ],
    };

    let audits: ClaimAudit[] = [];
    const onExport = vi.fn<(artifact: ArtifactSummary, venue: AcademicVenue) => void>();

    mockIPC((cmd) => {
      if (cmd === "research_charter_get") {
        return {
          projectId: PROJECT_ID,
          rq: "Test RQ",
          subQuestions: [],
          scopeIn: null,
          scopeOut: null,
          screeningCriteria: {},
          hypotheses: [],
          protocol: {},
          targetVenue: "iclr",
          status: "locked",
          updatedAt: 1700000000000,
        } satisfies ResearchCharter;
      }
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") {
        return [
          {
            id: "f1",
            projectId: PROJECT_ID,
            factCode: "N001",
            metric: "Accuracy",
            value: "94.2",
            uncertainty: null,
            unit: "%",
            condition: null,
            sourceFile: null,
            locator: null,
            sha256: null,
            status: "observed",
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
        ] satisfies ResultFact[];
      }
      if (cmd === "research_claim_audits_list") return audits;
      if (cmd === "research_manuscript_lint") return lintReport;
      if (cmd === "research_run_claim_auditor") {
        audits = [
          {
            id: "aud_1",
            projectId: PROJECT_ID,
            sectionId: "sec_1",
            claimCode: "C1",
            claimText: "Our method reaches {{fact:N001}} accuracy.",
            claimHash: "abcdef0123456789",
            evidenceLinks: ["fact:N001"],
            auditStatus: "supported",
            auditorNote: "Matches verified fact N001 (94.2%).",
            reviewItems: [],
            updatedAt: 1700000000000,
          },
          {
            id: "aud_2",
            projectId: PROJECT_ID,
            sectionId: "sec_1",
            claimCode: "C2",
            claimText: "Universal speedup on all hardware.",
            claimHash: "9876543210fedcba",
            evidenceLinks: [],
            auditStatus: "overclaimed",
            auditorNote: "Only benchmarked on H100 GPUs.",
            reviewItems: [],
            updatedAt: 1700000000000,
          },
        ];
        return {
          task: { ...AWAITING_SCOUT_TASK, id: "task_aud_1", skillId: "claim-citation-auditor", status: "completed" },
          lintReport,
          extractedClaimsCount: 2,
          skippedClaimsCount: 0,
          deltaClaimsCount: 2,
          llmCalled: true,
          outcome: null,
          audits,
        };
      }
      if (cmd === "research_manuscript_compile_artifact") {
        return {
          summary: {
            id: "art_ms_1",
            courseId: null,
            materialId: null,
            planId: null,
            taskId: null,
            skillId: "ks.research.manuscript",
            stage: "research",
            outputType: "document",
            title: "Compiled Paper",
            outLang: "en-US",
            detailTier: null,
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
          contentMd: "## Experiments\n\nOur method reaches 94.2% accuracy.",
          metadataJson: "{}",
          citations: {},
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={onExport} />,
    );

    await screen.findByTestId("section-tree-item-sec_1");

    // 1. Run Free Rust Linter
    fireEvent.click(screen.getByTestId("run-rust-linter-btn"));
    await screen.findByTestId("manuscript-lint-report");
    expect(screen.getByTestId("lint-error-count")).toHaveTextContent("1 Errors");
    expect(screen.getByTestId("lint-issue-broken_cite_chunk")).toBeInTheDocument();

    // 2. Run Isolated Claim & Citation Auditor
    fireEvent.click(screen.getByTestId("run-claim-auditor-btn"));
    await screen.findByTestId("claim-audit-C1");
    expect(screen.getByTestId("claim-verdict-C1")).toHaveTextContent("Supported");
    expect(screen.getByTestId("claim-verdict-C2")).toHaveTextContent("Overclaimed");

    // 3. Export Venue LaTeX / PDF pre-selected to Charter's ICLR venue
    fireEvent.click(screen.getByTestId("export-venue-latex-btn"));
    await waitFor(() => {
      expect(onExport).toHaveBeenCalledWith(
        expect.objectContaining({ id: "art_ms_1", skillId: "ks.research.manuscript" }),
        "iclr",
      );
    });
  });

  it("WorkbenchManuscriptPanel supports Grounded Section Drafting and Guarded Academic Polish (pass badge + hard-reject warning)", async () => {
    await i18n.changeLanguage("en-US");

    let sections: ManuscriptSection[] = [
      {
        id: "sec_exp",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "experiments",
        title: "Experiments",
        outline: ["Compare against FlashAttention-3"],
        draftMd: "[claim:C1] Initial draft.",
        glossary: { BSR: "Block-Sparse Routing" },
        version: 1,
        status: "outline",
        updatedAt: 1700000000000,
      },
    ];
    let audits: ClaimAudit[] = [];
    let polishCall = 0;
    const capturedDraftInputs: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") {
        return {
          projectId: PROJECT_ID,
          rq: "Does BSR accelerate 128k prefill?",
          subQuestions: [],
          scopeIn: null,
          scopeOut: null,
          screeningCriteria: {},
          hypotheses: [],
          protocol: {},
          targetVenue: "neurips",
          status: "draft",
          updatedAt: 1700000000000,
        } satisfies ResearchCharter;
      }
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return audits;
      if (cmd === "research_run_manuscript_drafter") {
        const { input } = args as { input: Record<string, unknown> };
        capturedDraftInputs.push(input);
        const draftedMd =
          "[claim:C1] BSR achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity.";
        sections = [
          {
            ...sections[0],
            draftMd: draftedMd,
            version: 2,
            status: "draft",
          },
        ];
        audits = [
          {
            id: "aud_unv_1",
            projectId: PROJECT_ID,
            sectionId: "sec_exp",
            claimCode: "C1",
            claimText: "BSR achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity.",
            claimHash: "hash_unv_1",
            evidenceLinks: [],
            auditStatus: "unverified",
            auditorNote: null,
            reviewItems: [],
            updatedAt: 1700000000000,
          },
        ];
        return {
          task: {
            ...AWAITING_SCOUT_TASK,
            id: "task_draft_1",
            skillId: "manuscript-drafter",
            status: "completed",
          },
          outcome: {
            agentId: "manuscript-drafter",
            text: "Drafted Experiments section binding N001.",
            finalText: "Drafted Experiments section binding N001.",
            stopReason: "completed",
            turnsUsed: 2,
            toolCallsUsed: 1,
            deniedToolCalls: 0,
            promptTokens: 300,
            completionTokens: 110,
            totalTokens: 410,
            costCny: 0.01,
            toolTrace: [],
          },
          section: sections[0],
          lintReport: {
            projectId: PROJECT_ID,
            targetVenue: "neurips",
            sectionCount: 1,
            errorCount: 0,
            warningCount: 0,
            infoCount: 0,
            issues: [],
          },
          unverifiedClaims: audits,
        };
      }
      if (cmd === "research_polish_manuscript_section") {
        polishCall += 1;
        if (polishCall === 1) {
          // 1st call: faithful polish passes invariants
          const polishedMd =
            "[claim:C1] BSR attains {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] at $O(n \\log n)$ cost.";
          sections = [{ ...sections[0], draftMd: polishedMd, version: 3 }];
          return {
            applied: true,
            retriesUsed: 0,
            section: sections[0],
            originalText: sections[0].draftMd,
            candidateText: polishedMd,
            invariants: {
              passed: true,
              beforeCounts: {
                chunkCitations: 1,
                bibCitations: 0,
                factMarkers: 1,
                claimMarkers: 1,
                mathFormulas: 1,
                numericTokens: 1,
              },
              afterCounts: {
                chunkCitations: 1,
                bibCitations: 0,
                factMarkers: 1,
                claimMarkers: 1,
                mathFormulas: 1,
                numericTokens: 1,
              },
              violations: [],
            },
            violations: [],
            promptTokens: 150,
            completionTokens: 60,
            costCny: 0.004,
          };
        }
        // 2nd call: dropped {{fact:N001}} -> hard-rejected, original draft preserved!
        const violation = {
          category: "fact_marker",
          kind: "missing",
          token: "{{fact:N001}}",
          beforeCount: 1,
          afterCount: 0,
          message: "Dropped fact_marker token '{{fact:N001}}' (expected 1, found 0)",
        };
        return {
          applied: false,
          retriesUsed: 1,
          section: sections[0],
          originalText: sections[0].draftMd,
          candidateText: "[claim:C1] BSR attains great accuracy [[cite:ck_1|p.4]].",
          invariants: {
            passed: false,
            beforeCounts: {
              chunkCitations: 1,
              bibCitations: 0,
              factMarkers: 1,
              claimMarkers: 1,
              mathFormulas: 1,
              numericTokens: 1,
            },
            afterCounts: {
              chunkCitations: 1,
              bibCitations: 0,
              factMarkers: 0,
              claimMarkers: 1,
              mathFormulas: 0,
              numericTokens: 0,
            },
            violations: [violation],
          },
          violations: [violation],
          promptTokens: 280,
          completionTokens: 90,
          costCny: 0.008,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />,
    );

    await screen.findByTestId("section-tree-item-sec_exp");

    // 1. Draft Section (Grounded) with focus instruction
    fireEvent.change(screen.getByTestId("drafter-focus-input"), {
      target: { value: "Focus on N001 speedup" },
    });
    fireEvent.click(screen.getByTestId("run-manuscript-drafter-btn"));

    await screen.findByTestId("drafter-result-banner");
    expect(capturedDraftInputs[0]).toMatchObject({
      projectId: PROJECT_ID,
      sectionId: "sec_exp",
      userFocus: "Focus on N001 speedup",
    });
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue(
      "[claim:C1] BSR achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity.",
    );
    await screen.findByTestId("claim-verdict-C1");
    expect(screen.getByTestId("claim-verdict-C1")).toHaveTextContent("Unverified");

    // 2. Guarded Academic Polish -> passes invariants and shows green preserved counts badge
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));
    await screen.findByTestId("polish-invariant-passed-badge");
    expect(screen.getByTestId("polish-invariant-passed-badge")).toHaveTextContent(
      "Token Invariants Preserved",
    );
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue(
      "[claim:C1] BSR attains {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] at $O(n \\log n)$ cost.",
    );

    // 3. Guarded Academic Polish hard-reject -> shows violation warning and keeps draft untouched!
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));
    await screen.findByTestId("polish-invariant-rejected-banner");
    expect(screen.getByTestId("polish-invariant-rejected-banner")).toHaveTextContent(
      "{{fact:N001}}",
    );
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue(
      "[claim:C1] BSR attains {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] at $O(n \\log n)$ cost.",
    );
    fireEvent.click(screen.getByTestId("polish-toggle-candidate-btn"));
    expect(screen.getByTestId("polish-rejected-candidate")).toHaveTextContent("great accuracy");
  });

  it("WorkbenchScoutPanel Design Advisor supports Scoping (Main, applies draft patch) and Red-Team (Reasoner, respects locked charter)", async () => {
    await i18n.changeLanguage("en-US");

    let savedCharter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Broad initial RQ",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: [],
      protocol: {},
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };
    const advisorCalls: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return savedCharter;
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "research_run_design_advisor") {
        const { input } = args as { input: Record<string, unknown> };
        advisorCalls.push(input);
        if (input.mode === "scoping") {
          savedCharter = {
            ...savedCharter,
            rq: "Can adaptive verification yield >=1.4x lossless speedup at T=0.8?",
            scopeOut: "Lossy quantization",
          };
          return {
            task: {
              ...AWAITING_SCOUT_TASK,
              id: "task_adv_1",
              skillId: "research-design-advisor",
              status: "completed",
            },
            mode: "scoping",
            roleUsed: "main",
            outcome: {
              agentId: "research-design-advisor",
              text: "Socratic RQ Diagnosis: sharpened falsifiable 1.4x threshold.",
              finalText: "Socratic RQ Diagnosis: sharpened falsifiable 1.4x threshold.",
              stopReason: "completed",
              turnsUsed: 2,
              toolCallsUsed: 1,
              deniedToolCalls: 0,
              promptTokens: 200,
              completionTokens: 80,
              totalTokens: 280,
              costCny: 0.005,
              toolTrace: [],
            },
            charter: savedCharter,
            charterLocked: false,
            patchApplied: true,
            proposedPatch: {
              rq: savedCharter.rq,
              scopeOut: "Lossy quantization",
            },
          };
        }
        // Red-team on locked charter
        savedCharter = { ...savedCharter, status: "locked" };
        return {
          task: {
            ...AWAITING_SCOUT_TASK,
            id: "task_adv_2",
            skillId: "research-design-advisor",
            status: "completed",
          },
          mode: "red_team",
          roleUsed: "reasoner",
          outcome: {
            agentId: "research-design-advisor",
            text: "Reviewer #2 Critique: missing EAGLE-2 baseline and 3-seed CI.",
            finalText: "Reviewer #2 Critique: missing EAGLE-2 baseline and 3-seed CI.",
            stopReason: "completed",
            turnsUsed: 2,
            toolCallsUsed: 1,
            deniedToolCalls: 0,
            promptTokens: 320,
            completionTokens: 120,
            totalTokens: 440,
            costCny: 0.015,
            toolTrace: [],
          },
          charter: savedCharter,
          charterLocked: true,
          patchApplied: false,
          proposedPatch: {
            patch: { protocol: { requiredBaselines: ["EAGLE-2"] } },
            locked: true,
            applied: false,
          },
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );

    await screen.findByDisplayValue("Broad initial RQ");

    // 1. Scoping mode (default) applies patch to draft charter and updates RQ field live
    fireEvent.change(screen.getByTestId("advisor-question-input"), {
      target: { value: "Make our RQ falsifiable" },
    });
    fireEvent.click(screen.getByTestId("run-design-advisor-btn"));

    await screen.findByTestId("design-advisor-result");
    expect(advisorCalls[0]).toMatchObject({
      projectId: PROJECT_ID,
      mode: "scoping",
      question: "Make our RQ falsifiable",
    });
    expect(screen.getByTestId("advisor-role-badge")).toHaveTextContent("main");
    expect(screen.getByTestId("advisor-patch-status-badge")).toHaveTextContent(
      "Charter Patch Applied",
    );
    expect(screen.getByTestId("charter-rq-input")).toHaveValue(
      "Can adaptive verification yield >=1.4x lossless speedup at T=0.8?",
    );

    // 2. Switch to Red-Team Protocol Critic -> invokes reasoner & displays Locked recommendation badge
    fireEvent.click(screen.getByTestId("advisor-mode-red-team"));
    fireEvent.change(screen.getByTestId("advisor-question-input"), {
      target: { value: "Attack our baselines" },
    });
    fireEvent.click(screen.getByTestId("run-design-advisor-btn"));

    await waitFor(() => {
      expect(screen.getByTestId("advisor-role-badge")).toHaveTextContent("reasoner");
    });
    expect(advisorCalls[1]).toMatchObject({
      projectId: PROJECT_ID,
      mode: "red_team",
      question: "Attack our baselines",
    });
    expect(screen.getByTestId("advisor-patch-status-badge")).toHaveTextContent(
      "Charter Locked — Recommendation Only",
    );
    expect(screen.getByTestId("advisor-critique-text")).toHaveTextContent("EAGLE-2");
    expect(screen.getByTestId("advisor-proposed-patch")).toHaveTextContent("requiredBaselines");
  });

  it("WorkbenchScoutPanel isolates awaitingTask to literature-scout, preserves candidate stage, supports HITL cancel, and edits hypotheses/protocol (R2-09, R2-11)", async () => {
    await i18n.changeLanguage("en-US");

    let savedCharter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Initial RQ",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: [{ id: "H1", statement: "Sparse routing cuts latency by 30%" }],
      protocol: { datasets: ["LongBench"], seeds: [42, 43] },
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };
    const screenings: ResearchScreening[] = [
      {
        id: "scr_cand",
        projectId: PROJECT_ID,
        paperId: null,
        externalId: "doi:10.1000/cand",
        title: "Untriaged Candidate Paper",
        authors: ["Alice"],
        year: 2024,
        venue: "ICML",
        queryProvenance: "openalex:sparse",
        stage: "candidate",
        reason: "Needs human triage",
        decidedBy: "agent",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
      {
        id: "scr_tain",
        projectId: PROJECT_ID,
        paperId: null,
        externalId: "doi:10.1000/tain",
        title: "Included Paper",
        authors: ["Bob"],
        year: 2024,
        venue: "NeurIPS",
        queryProvenance: "openalex:sparse",
        stage: "ta_in",
        reason: "Strong match",
        decidedBy: "agent",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    let tasks: WorkbenchTaskView[] = [
      {
        ...AWAITING_SCOUT_TASK,
        id: "task_unrelated_auditor",
        skillId: "claim-citation-auditor",
        status: "awaiting_approval",
      },
    ];
    const approvedPayloads: Array<Record<string, unknown>> = [];
    const cancelledTaskIds: string[] = [];
    const charterSaves: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return savedCharter;
      if (cmd === "research_charter_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        charterSaves.push(input);
        savedCharter = { ...savedCharter, ...input } as ResearchCharter;
        return savedCharter;
      }
      if (cmd === "research_screening_list") return screenings;
      if (cmd === "research_evidence_list") return [];
      if (cmd === "task_list") return tasks;
      if (cmd === "research_approve_scout_checkpoint") {
        const { input } = args as { input: Record<string, unknown> };
        approvedPayloads.push(input);
        tasks = [{ ...AWAITING_SCOUT_TASK, status: "completed" }];
        return {
          task: tasks[0],
          updatedScreenings: screenings,
          seededEvidence: [],
        };
      }
      if (cmd === "task_cancel") {
        const { taskId } = args as { taskId: string };
        cancelledTaskIds.push(taskId);
        tasks = [{ ...AWAITING_SCOUT_TASK, id: taskId, status: "cancelled" }];
        return tasks[0];
      }
      return undefined;
    });

    const first = renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );

    // 1. Renders hypotheses & protocol from charter and saves updated hypotheses/protocol
    await screen.findByDisplayValue("Initial RQ");
    const hypInput = screen.getByTestId("charter-hypotheses-input");
    const protoInput = screen.getByTestId("charter-protocol-input");
    await waitFor(() => {
      expect((hypInput as HTMLTextAreaElement).value).toContain("Sparse routing cuts latency by 30%");
    });
    expect((protoInput as HTMLTextAreaElement).value).toContain("LongBench");

    // Non-scout awaiting_approval task must NOT hijack the Scout HITL banner!
    expect(screen.queryByTestId("scout-hitl-banner")).not.toBeInTheDocument();

    fireEvent.change(hypInput, {
      target: { value: '["H1: Updated hypothesis"]' },
    });
    fireEvent.change(protoInput, {
      target: { value: '{"datasets":["MMLU"],"seeds":[1,2,3]}' },
    });
    fireEvent.click(screen.getByTestId("charter-save-btn"));
    await waitFor(() => expect(charterSaves).toHaveLength(1));
    expect(charterSaves[0].hypotheses).toEqual(["H1: Updated hypothesis"]);
    expect(charterSaves[0].protocol).toEqual({ datasets: ["MMLU"], seeds: [1, 2, 3] });
    first.unmount();

    // 2. With a real literature-scout awaiting_approval task:
    // Approving preserves untouched "candidate" stage (does NOT coerce to "ta_in")
    tasks = [AWAITING_SCOUT_TASK];
    const second = renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );
    await screen.findByTestId("scout-hitl-banner");
    fireEvent.click(screen.getByTestId("scout-approve-checkpoint-btn"));
    await waitFor(() => expect(approvedPayloads).toHaveLength(1));
    const decisions = approvedPayloads[0].decisions as Array<{
      screeningId: string;
      stage: string;
    }>;
    const candDecision = decisions.find((d) => d.screeningId === "scr_cand");
    const taInDecision = decisions.find((d) => d.screeningId === "scr_tain");
    expect(candDecision?.stage).toBe("candidate");
    expect(taInDecision?.stage).toBe("ta_in");
    second.unmount();

    // 3. Cancel checkpoint button invokes task_cancel and dismisses HITL banner
    tasks = [AWAITING_SCOUT_TASK];
    renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );
    await screen.findByTestId("scout-hitl-banner");
    fireEvent.click(screen.getByTestId("scout-cancel-checkpoint-btn"));
    await waitFor(() => expect(cancelledTaskIds).toEqual(["task_scout_1"]));
    await waitFor(() =>
      expect(screen.queryByTestId("scout-hitl-banner")).not.toBeInTheDocument(),
    );
  });

  it("WorkbenchManuscriptPanel disables Draft/Polish when locked and flush-saves dirty draftMd before Guarded Polish (R2-10)", async () => {
    await i18n.changeLanguage("en-US");

    const draftSection: ManuscriptSection = {
      id: "sec_draft_1",
      projectId: PROJECT_ID,
      parentId: null,
      ord: 0,
      slug: "method",
      title: "Method",
      outline: [],
      draftMd: "Original saved draft.",
      glossary: {},
      version: 1,
      status: "draft",
      updatedAt: 1700000000000,
    };
    const lockedSection: ManuscriptSection = {
      id: "sec_locked_2",
      projectId: PROJECT_ID,
      parentId: null,
      ord: 1,
      slug: "results",
      title: "Results",
      outline: [],
      draftMd: "Locked final prose.",
      glossary: {},
      version: 3,
      status: "locked",
      updatedAt: 1700000000000,
    };
    let sections: ManuscriptSection[] = [draftSection, lockedSection];
    const callOrder: string[] = [];
    const upsertedDrafts: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") {
        return {
          projectId: PROJECT_ID,
          rq: "Test RQ",
          subQuestions: [],
          scopeIn: null,
          scopeOut: null,
          screeningCriteria: {},
          hypotheses: [],
          protocol: {},
          targetVenue: "neurips",
          status: "draft",
          updatedAt: 1700000000000,
        } satisfies ResearchCharter;
      }
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "research_manuscript_upsert") {
        const { input } = args as { input: { draftMd?: string } };
        callOrder.push("upsert");
        upsertedDrafts.push(input.draftMd ?? "");
        sections = sections.map((s) =>
          s.id === "sec_draft_1"
            ? { ...s, draftMd: input.draftMd ?? s.draftMd, version: s.version + 1 }
            : s,
        );
        return sections[0];
      }
      if (cmd === "research_polish_manuscript_section") {
        callOrder.push("polish");
        return {
          section: { ...sections[0], draftMd: "Polished unsaved edit.", version: 3 },
          applied: true,
          retriesUsed: 0,
          candidateText: "Polished unsaved edit.",
          invariants: {
            beforeCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 0,
              claimMarkers: 0,
              mathFormulas: 0,
              numericTokens: 0,
            },
            afterCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 0,
              claimMarkers: 0,
              mathFormulas: 0,
              numericTokens: 0,
            },
            passed: true,
            violations: [],
          },
          violations: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />,
    );

    // 1. Edit draftMd without clicking Save -> clicking Guarded Polish flush-saves via manuscriptUpsert first!
    const editor = await screen.findByDisplayValue("Original saved draft.");
    fireEvent.change(editor, { target: { value: "Dirty unsaved edit in textarea." } });
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));

    await screen.findByTestId("polish-invariant-passed-badge");
    expect(callOrder).toEqual(["upsert", "polish"]);
    expect(upsertedDrafts).toEqual(["Dirty unsaved edit in textarea."]);

    // 2. Switch to locked section -> Draft & Polish disabled and locked banner visible
    fireEvent.click(screen.getByTestId("section-tree-item-sec_locked_2"));
    expect(await screen.findByTestId("section-locked-banner")).toBeInTheDocument();
    expect(screen.getByTestId("run-manuscript-drafter-btn")).toBeDisabled();
    expect(screen.getByTestId("run-guarded-polish-btn")).toBeDisabled();
  });

  it("WorkbenchScoutPanel round-trips [H1]/[H2] hypotheses tags and still rejects malformed JSON (M2 edge-case)", async () => {
    await i18n.changeLanguage("en-US");

    let savedCharter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Latency Study",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: ["[H1] Sparse routing cuts latency", "[H2] Accuracy holds"],
      protocol: {},
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };
    const charterSaves: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return savedCharter;
      if (cmd === "research_charter_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        charterSaves.push(input);
        savedCharter = { ...savedCharter, ...input } as ResearchCharter;
        return savedCharter;
      }
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return [];
      if (cmd === "task_list") return [];
      return undefined;
    });

    renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />,
    );

    const hypInput = await screen.findByTestId("charter-hypotheses-input");
    await waitFor(() => {
      expect((hypInput as HTMLTextAreaElement).value).toBe(
        JSON.stringify(["[H1] Sparse routing cuts latency", "[H2] Accuracy holds"], null, 2),
      );
    });

    // Save loaded [H1]/[H2] lines cleanly without invalidHypothesesJson error
    fireEvent.click(screen.getByTestId("charter-save-btn"));
    await screen.findByText("Research Charter saved.");
    expect(charterSaves[0].hypotheses).toEqual([
      "[H1] Sparse routing cuts latency",
      "[H2] Accuracy holds",
    ]);

    // Manually enter [H1] foo\n[H2] bar -> saves as array
    fireEvent.change(hypInput, { target: { value: "[H1] foo\n[H2] bar" } });
    fireEvent.click(screen.getByTestId("charter-save-btn"));
    await waitFor(() => expect(charterSaves).toHaveLength(2));
    expect(charterSaves[1].hypotheses).toEqual(["[H1] foo", "[H2] bar"]);

    // Malformed JSON array still triggers invalidHypothesesJson error
    fireEvent.change(hypInput, { target: { value: '["unclosed' } });
    fireEvent.click(screen.getByTestId("charter-save-btn"));
    await waitFor(() => {
      expect(screen.getByText(/Invalid JSON|hypotheses/i)).toBeInTheDocument();
    });
    expect(charterSaves).toHaveLength(2);
  });

  it.each([
    ["save-section-btn", "research_manuscript_upsert"],
    ["run-guarded-polish-btn", "research_polish_manuscript_section"],
    ["run-manuscript-drafter-btn", "research_run_manuscript_drafter"],
  ])("preserves text typed during %s and saves against the returned version", async (button, command) => {
    const base: ManuscriptSection = {
      id: "a", projectId: PROJECT_ID, parentId: null, ord: 0, slug: "intro", title: "Intro",
      outline: [], draftMd: "Before", glossary: {}, version: 1, status: "draft", updatedAt: 1,
    };
    const sections = [
      base,
      { ...base, id: "b", ord: 1, title: "Child", parentId: "a" },
      { ...base, id: "c", ord: 2, title: "Grandchild", parentId: "b" },
    ];
    let finish: (() => void) | undefined;
    const saves: unknown[] = [];
    mockIPC(async (cmd, args) => {
      if (cmd === "research_manuscript_list") return [...sections];
      if (cmd === "research_result_facts_list" || cmd === "research_claim_audits_list") return [];
      if (cmd === "research_manuscript_upsert") saves.push((args as { input: unknown }).input);
      if (cmd === command && !finish) {
        await new Promise<void>((resolve) => { finish = resolve; });
        sections[0] = { ...base, draftMd: "Saved copy", version: 2 };
        return cmd === "research_manuscript_upsert"
          ? sections[0]
          : { applied: true, section: sections[0], unverifiedClaims: [], lintReport: null };
      }
      if (cmd === "research_manuscript_upsert") {
        sections[0] = { ...base, draftMd: "Later edits", version: 3 };
        return sections[0];
      }
      return null;
    });
    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />,
    );
    const editor = await screen.findByDisplayValue("Before");
    expect(screen.getByTestId("section-parent-select").querySelectorAll("option")).toHaveLength(1);
    if (command === "research_manuscript_upsert") {
      fireEvent.change(editor, { target: { value: "Saved copy" } });
    }
    fireEvent.click(screen.getByTestId(button));
    await waitFor(() => expect(finish).toBeDefined());
    fireEvent.change(editor, { target: { value: "Later edits" } });
    finish!();
    expect(await screen.findByTestId("section-saved-comparison")).toHaveTextContent("Saved copy");
    expect(editor).toHaveValue("Later edits");
    await waitFor(() => expect(screen.getByTestId("save-section-btn")).toBeEnabled());
    fireEvent.click(screen.getByTestId("save-section-btn"));
    await waitFor(() => expect(saves.at(-1)).toMatchObject({
      id: "a", expectedVersion: 2, parentId: null, draftMd: "Later edits",
    }));
    await waitFor(() => expect(screen.queryByTestId("section-saved-comparison")).not.toBeInTheDocument());
  });

  it("WorkbenchManuscriptPanel avoids cross-section clobbering, locks immediately on status='locked', and flushes dirty title before polish (M2 edge-case)", async () => {
    await i18n.changeLanguage("en-US");

    const secA: ManuscriptSection = {
      id: "sec_a",
      projectId: PROJECT_ID,
      parentId: null,
      ord: 0,
      slug: "intro",
      title: "Introduction",
      outline: [],
      draftMd: "Section A original draft.",
      glossary: {},
      version: 1,
      status: "draft",
      updatedAt: 1700000000000,
    };
    const secB: ManuscriptSection = {
      id: "sec_b",
      projectId: PROJECT_ID,
      parentId: null,
      ord: 1,
      slug: "method",
      title: "Method",
      outline: [],
      draftMd: "Section B must stay intact.",
      glossary: {},
      version: 1,
      status: "draft",
      updatedAt: 1700000000000,
    };
    let sections: ManuscriptSection[] = [secA, secB];
    let resolvePolishA!: (val: unknown) => void;
    const callOrder: string[] = [];
    const upsertedTitles: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") {
        return {
          projectId: PROJECT_ID,
          rq: "Test RQ",
          subQuestions: [],
          scopeIn: null,
          scopeOut: null,
          screeningCriteria: {},
          hypotheses: [],
          protocol: {},
          targetVenue: "neurips",
          status: "draft",
          updatedAt: 1700000000000,
        } satisfies ResearchCharter;
      }
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "research_manuscript_upsert") {
        const { input } = args as { input: { id?: string; title?: string } };
        callOrder.push("upsert");
        upsertedTitles.push(input.title ?? "");
        sections = sections.map((s) =>
          s.id === input.id ? { ...s, title: input.title ?? s.title, version: s.version + 1 } : s,
        );
        return sections.find((s) => s.id === input.id) ?? sections[0];
      }
      if (cmd === "research_polish_manuscript_section") {
        const { input } = args as { input: { sectionId: string } };
        callOrder.push(`polish:${input.sectionId}`);
        if (input.sectionId === "sec_a") {
          return new Promise((resolve) => {
            resolvePolishA = resolve;
          });
        }
        return {
          section: { ...secB, draftMd: "Section B polished cleanly.", version: 2 },
          applied: true,
          retriesUsed: 0,
          candidateText: "Section B polished cleanly.",
          invariants: {
            beforeCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 0,
              claimMarkers: 0,
              mathFormulas: 0,
              numericTokens: 0,
            },
            afterCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 0,
              claimMarkers: 0,
              mathFormulas: 0,
              numericTokens: 0,
            },
            passed: true,
            violations: [],
          },
          violations: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />,
    );

    await screen.findByDisplayValue("Section A original draft.");

    // 1. Start Guarded Polish on Section A (deferred), then switch to Section B before it resolves
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));
    await waitFor(() => expect(callOrder).toEqual(["polish:sec_a"]));

    fireEvent.click(screen.getByTestId("section-tree-item-sec_b"));
    const editorB = await screen.findByDisplayValue("Section B must stay intact.");
    expect(editorB).toHaveValue("Section B must stay intact.");

    // Resolve Section A's polish -> Section B's draftMd must NOT be overwritten!
    resolvePolishA({
      section: { ...secA, draftMd: "Section A polished LATE", version: 2 },
      applied: true,
      retriesUsed: 0,
      candidateText: "Section A polished LATE",
      invariants: {
        beforeCounts: {
          chunkCitations: 0,
          bibCitations: 0,
          factMarkers: 0,
          claimMarkers: 0,
          mathFormulas: 0,
          numericTokens: 0,
        },
        afterCounts: {
          chunkCitations: 0,
          bibCitations: 0,
          factMarkers: 0,
          claimMarkers: 0,
          mathFormulas: 0,
          numericTokens: 0,
        },
        passed: true,
        violations: [],
      },
      violations: [],
    });

    await waitFor(() => expect(screen.getByTestId("run-guarded-polish-btn")).toBeEnabled());
    expect(screen.queryByTestId("polish-invariant-passed-badge")).not.toBeInTheDocument();
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue("Section B must stay intact.");

    // 2. Edit title (without changing draftMd) -> Polish flush-saves via manuscriptUpsert first!
    fireEvent.change(screen.getByTestId("section-title-input"), {
      target: { value: "Method Updated Title" },
    });
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));
    await waitFor(() => expect(callOrder).toEqual(["polish:sec_a", "upsert", "polish:sec_b"]));
    expect(upsertedTitles).toEqual(["Method Updated Title"]);

    // 3. Changing status dropdown to 'locked' (even before saving) immediately disables Draft/Polish & shows banner
    fireEvent.change(screen.getByTestId("section-status-select"), {
      target: { value: "locked" },
    });
    expect(await screen.findByTestId("section-locked-banner")).toBeInTheDocument();
    expect(screen.getByTestId("run-manuscript-drafter-btn")).toBeDisabled();
    expect(screen.getByTestId("run-guarded-polish-btn")).toBeDisabled();
  });

  it("WorkbenchDatasetPanel manages dataset specs, enforces frozen write-lock guard, and runs Dataset Architect", async () => {
    await i18n.changeLanguage("en-US");

    let specs: ResearchDatasetSpec[] = [
      {
        id: "ds_frozen_1",
        projectId: PROJECT_ID,
        name: "SWE-bench-Verified",
        role: "benchmark",
        sourceProvenance: "Official benchmark split",
        schema: { instance_id: "string", patch: "diff" },
        splitStrategy: { test: 500 },
        leakageChecks: ["SHA-256 commit cutoff"],
        biasNotes: "Python only",
        qualityRubric: "Unit test execution verified",
        sampleSizeTarget: "500",
        license: "MIT",
        status: "frozen",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    const architectInputs: Array<Record<string, unknown>> = [];
    const upsertCalls: Array<Record<string, unknown>> = [];
    const unfreezeCalls: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_dataset_specs_list") return specs;
      if (cmd === "research_dataset_spec_unfreeze") {
        const payload = (args ?? {}) as Record<string, unknown>;
        unfreezeCalls.push(payload);
        const targetIdx = specs.findIndex(
          (s) => s.id === payload.id && s.projectId === payload.projectId && s.status === "frozen",
        );
        if (targetIdx < 0) {
          throw {
            code: "dataset_spec_conflict",
            message: "dataset_spec_conflict: Dataset spec is not frozen",
          };
        }
        const updated: ResearchDatasetSpec = {
          ...specs[targetIdx],
          status: "validated",
          updatedAt: specs[targetIdx].updatedAt + 1000,
        };
        specs = specs.map((s, idx) => (idx === targetIdx ? updated : s));
        return updated;
      }
      if (cmd === "research_dataset_spec_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        upsertCalls.push(input);
        const existingIdx = specs.findIndex(
          (s) =>
            (typeof input.id === "string" && s.id === input.id) ||
            (!input.id && s.name === String(input.name ?? "").trim()),
        );
        if (existingIdx >= 0 && specs[existingIdx].status === "frozen") {
          throw {
            code: "dataset_spec_frozen",
            message: `dataset_spec_frozen: Dataset spec '${specs[existingIdx].name}' is frozen and cannot be overwritten until unfrozen`,
          };
        }
        const record: ResearchDatasetSpec = {
          id: typeof input.id === "string" ? input.id : `ds_${specs.length + 1}`,
          projectId: PROJECT_ID,
          name: String(input.name ?? ""),
          role: (input.role as ResearchDatasetSpec["role"]) ?? "primary",
          sourceProvenance: (input.sourceProvenance as string | null) ?? null,
          schema: input.schema ?? {},
          splitStrategy: input.splitStrategy ?? {},
          leakageChecks: (input.leakageChecks as string[]) ?? [],
          biasNotes: (input.biasNotes as string | null) ?? null,
          qualityRubric: (input.qualityRubric as string | null) ?? null,
          sampleSizeTarget: (input.sampleSizeTarget as string | null) ?? null,
          license: (input.license as string | null) ?? null,
          status: (input.status as ResearchDatasetSpec["status"]) ?? "draft",
          createdAt: 1700000000000,
          updatedAt: 1700000001000,
        };
        if (existingIdx >= 0) {
          specs = specs.map((s, idx) => (idx === existingIdx ? record : s));
        } else {
          specs = [record, ...specs];
        }
        return record;
      }
      if (cmd === "research_run_dataset_architect") {
        const { input } = args as { input: Record<string, unknown> };
        architectInputs.push(input);
        const generated: ResearchDatasetSpec = {
          id: "ds_arch_1",
          projectId: PROJECT_ID,
          name: "LongCodeBench-128K",
          role: "primary",
          sourceProvenance: "2025-Q4 Apache-2.0 repos",
          schema: { context: "string", patch: "diff" },
          splitStrategy: { train: 0.8, val: 0.1, test: 0.1, groupBy: "repo_owner" },
          leakageChecks: ["13-gram decontamination"],
          biasNotes: "Rust & Python focus",
          qualityRubric: "Executable test suite pass",
          sampleSizeTarget: "10,000",
          license: "Apache-2.0",
          status: "validated",
          createdAt: 1700000002000,
          updatedAt: 1700000002000,
        };
        specs = [generated, ...specs];
        return {
          task: {
            ...AWAITING_SCOUT_TASK,
            id: "task_ds_1",
            skillId: "dataset-architect",
            status: "completed",
            progressPct: 100,
          },
          outcome: {
            agentId: "dataset-architect",
            text: "[Hypothesis] Temporal split prevents pretraining leakage.",
            finalText: "[Hypothesis] Temporal split prevents pretraining leakage.",
            stopReason: "completed",
            turnsUsed: 4,
            toolCallsUsed: 3,
            deniedToolCalls: 0,
            promptTokens: 500,
            completionTokens: 220,
            totalTokens: 720,
            costCny: 0.01,
            toolTrace: [],
            epistemicReport: {
              mode: "exploration",
              passed: true,
              errorCount: 0,
              warningCount: 0,
              violations: [],
              sanitizedText: "[Hypothesis] Temporal split prevents pretraining leakage.",
            },
          },
          specs,
        };
      }
      if (cmd === "agent_memories_list") return [];
      return undefined;
    });

    const onEpistemicReport = vi.fn();
    renderWithProviders(
      <WorkbenchDatasetPanel
        projectId={PROJECT_ID}
        epistemicMode="exploration"
        onEpistemicReport={onEpistemicReport}
      />,
    );

    // Frozen spec displays guard banner and hides edit/delete buttons until unfrozen
    expect(await screen.findByTestId("dataset-frozen-guard-ds_frozen_1")).toBeInTheDocument();
    expect(screen.queryByTestId("dataset-edit-btn-ds_frozen_1")).not.toBeInTheDocument();

    // Clicking Unfreeze opens confirmation modal FIRST without making any write IPC calls
    fireEvent.click(screen.getByTestId("dataset-unfreeze-btn-ds_frozen_1"));
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    expect(unfreezeCalls).toHaveLength(0);
    expect(upsertCalls).toHaveLength(0);
    expect(screen.queryByTestId("dataset-edit-btn-ds_frozen_1")).not.toBeInTheDocument();

    // Cancel confirmation -> 0 IPC writes, spec remains frozen
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    await waitFor(() => {
      expect(screen.queryByTestId("confirm-modal")).not.toBeInTheDocument();
    });
    expect(unfreezeCalls).toHaveLength(0);
    expect(upsertCalls).toHaveLength(0);
    expect(specs[0].status).toBe("frozen");
    expect(screen.getByTestId("dataset-frozen-guard-ds_frozen_1")).toBeInTheDocument();
    expect(screen.queryByTestId("dataset-edit-btn-ds_frozen_1")).not.toBeInTheDocument();

    // Confirm unfreeze -> sends ONLY { projectId, id } via research_dataset_spec_unfreeze and reloads to Validated
    fireEvent.click(screen.getByTestId("dataset-unfreeze-btn-ds_frozen_1"));
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    expect(await screen.findByTestId("dataset-edit-btn-ds_frozen_1")).toBeInTheDocument();
    expect(unfreezeCalls).toEqual([{ projectId: PROJECT_ID, id: "ds_frozen_1" }]);
    expect(upsertCalls).toHaveLength(0);

    // Run Dataset Architect specialized agent
    fireEvent.change(screen.getByTestId("dataset-architect-focus-input"), {
      target: { value: "Design 128K code benchmark with temporal decontamination" },
    });
    fireEvent.click(screen.getByTestId("run-dataset-architect-btn"));

    expect(await screen.findByTestId("dataset-architect-report")).toHaveTextContent(
      "Temporal split prevents pretraining leakage",
    );
    expect(screen.getByTestId("dataset-epistemic-badge")).toHaveTextContent(
      "Epistemic Check Passed",
    );
    expect(architectInputs[0]?.epistemicMode).toBe("exploration");
    expect(onEpistemicReport).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("dataset-spec-card-ds_arch_1")).toHaveTextContent(
      "LongCodeBench-128K",
    );

    // Manual dataset spec creation with JSON schema & split strategy
    fireEvent.click(screen.getByTestId("dataset-new-spec-btn"));
    fireEvent.change(screen.getByTestId("dataset-name-input"), {
      target: { value: "SyntheticAblationSet" },
    });
    fireEvent.change(screen.getByTestId("dataset-role-select"), {
      target: { value: "synthetic" },
    });
    fireEvent.change(screen.getByTestId("dataset-schema-input"), {
      target: { value: '{"prompt": "string", "target": "string"}' },
    });
    fireEvent.change(screen.getByTestId("dataset-split-input"), {
      target: { value: '{"eval": 1.0}' },
    });
    fireEvent.click(screen.getByTestId("dataset-save-btn"));

    await screen.findByText(/Dataset spec "SyntheticAblationSet" saved/i);
  });

  it("WorkbenchDatasetPanel dismisses stale open edit draft when freezing and surfaces dataset_spec_frozen on same-name New Spec conflict", async () => {
    await i18n.changeLanguage("en-US");

    const frozenOriginal: ResearchDatasetSpec = {
      id: "ds_frozen_keep",
      projectId: PROJECT_ID,
      name: "GoldHoldout-v1",
      role: "evaluation",
      sourceProvenance: "Immutable holdout split",
      schema: { id: "string", gold: "string" },
      splitStrategy: { test: 1.0 },
      leakageChecks: ["exact-match"],
      biasNotes: "Original bias notes",
      qualityRubric: "Human verified",
      sampleSizeTarget: "1,000",
      license: "MIT",
      status: "frozen",
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const editableInitial: ResearchDatasetSpec = {
      id: "ds_editable_1",
      projectId: PROJECT_ID,
      name: "WorkingCorpus-v1",
      role: "primary",
      sourceProvenance: "Initial working split",
      schema: { prompt: "string" },
      splitStrategy: { train: 1.0 },
      leakageChecks: [],
      biasNotes: "Editable note",
      qualityRubric: null,
      sampleSizeTarget: "5,000",
      license: "Apache-2.0",
      status: "validated",
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    let specs: ResearchDatasetSpec[] = [frozenOriginal, editableInitial];
    const freezeCalls: unknown[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_dataset_specs_list") return specs;
      if (cmd === "research_dataset_spec_freeze") {
        freezeCalls.push(args);
        const frozen = { ...specs[1], status: "frozen" as const };
        specs = [specs[0], frozen];
        return frozen;
      }
      if (cmd === "research_dataset_spec_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        const trimmedName = String(input.name ?? "").trim();
        const match = specs.find(
          (s) =>
            (typeof input.id === "string" && s.id === input.id) ||
            (!input.id && s.name === trimmedName),
        );
        if (match && match.status === "frozen") {
          throw {
            code: "dataset_spec_frozen",
            message: `dataset_spec_frozen: Dataset spec '${match.name}' is frozen and cannot be overwritten until unfrozen`,
          };
        }
        const updated: ResearchDatasetSpec = {
          ...(match ?? editableInitial),
          name: trimmedName,
          status: (input.status as ResearchDatasetSpec["status"]) ?? "draft",
          updatedAt: 1700000005000,
        };
        specs = specs.map((s) => (s.id === updated.id ? updated : s));
        return updated;
      }
      return undefined;
    });

    renderWithProviders(<WorkbenchDatasetPanel projectId={PROJECT_ID} />);

    // 1. Open edit form on ds_editable_1, start editing, then click Freeze on the card -> stale form closes
    fireEvent.click(await screen.findByTestId("dataset-edit-btn-ds_editable_1"));
    expect(screen.getByTestId("dataset-spec-form")).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("dataset-name-input"), {
      target: { value: "StaleEditedNameBeforeFreeze" },
    });

    // An agent saved newer content after the card rendered. Freeze must not replay the card.
    specs = [frozenOriginal, { ...editableInitial, name: "Latest", biasNotes: "New findings" }];
    fireEvent.click(screen.getByTestId("dataset-freeze-btn-ds_editable_1"));
    await waitFor(() => {
      expect(screen.getByTestId("dataset-frozen-guard-ds_editable_1")).toBeInTheDocument();
    });
    expect(freezeCalls).toEqual([{ projectId: PROJECT_ID, id: "ds_editable_1" }]);
    expect(specs[1]).toMatchObject({ name: "Latest", biasNotes: "New findings", status: "frozen" });
    expect(screen.queryByTestId("dataset-spec-form")).not.toBeInTheDocument();

    // 2. Open New Dataset Spec with same name as frozen GoldHoldout-v1 -> rejected with dataset_spec_frozen banner
    fireEvent.click(screen.getByTestId("dataset-new-spec-btn"));
    fireEvent.change(screen.getByTestId("dataset-name-input"), {
      target: { value: "GoldHoldout-v1" },
    });
    fireEvent.click(screen.getByTestId("dataset-save-btn"));

    const errBanner = await screen.findByTestId("dataset-error-banner");
    expect(errBanner).toHaveTextContent(/frozen/i);
    expect(specs[0]).toEqual(frozenOriginal);
  });

  it("WorkbenchExperimentPanel binds SHA-256 result_fact chips and runs grounded Experiment Analyst", async () => {
    await i18n.changeLanguage("en-US");

    const facts: ResultFact[] = [
      {
        id: "f_n001",
        projectId: PROJECT_ID,
        factCode: "N001",
        metric: "Prefill Speedup",
        value: "2.41",
        uncertainty: "±0.05",
        unit: "x",
        condition: "128K Hopper",
        sourceFile: "bench.csv",
        locator: "row:1",
        sha256: "deadbeef12345678",
        status: "observed",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    let plans: ResearchExperimentPlan[] = [];
    const analystInputs: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_result_facts_list") return facts;
      if (cmd === "research_experiment_plans_list") return plans;
      if (cmd === "research_experiment_plan_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        const created: ResearchExperimentPlan = {
          id: "exp_1",
          projectId: PROJECT_ID,
          title: String(input.title ?? ""),
          hypothesisRef: (input.hypothesisRef as string | null) ?? null,
          baselines: (input.baselines as string[]) ?? [],
          ablations: (input.ablations as string[]) ?? [],
          metrics: (input.metrics as string[]) ?? [],
          statisticalTests: input.statisticalTests ?? {},
          boundFactCodes: (input.boundFactCodes as string[]) ?? [],
          interpretationMd: String(input.interpretationMd ?? ""),
          anomalyNotes: (input.anomalyNotes as string | null) ?? null,
          status: (input.status as ResearchExperimentPlan["status"]) ?? "planned",
          createdAt: 1700000000000,
          updatedAt: 1700000001000,
        };
        plans = [created, ...plans];
        return created;
      }
      if (cmd === "research_run_experiment_analyst") {
        const { input } = args as { input: Record<string, unknown> };
        analystInputs.push(input);
        return {
          task: {
            ...AWAITING_SCOUT_TASK,
            id: "task_exp_1",
            skillId: "experiment-analyst",
            status: "completed",
            progressPct: 100,
          },
          outcome: {
            agentId: "experiment-analyst",
            text: "Observed speedup {{fact:N001}} holds across 3 seeds.",
            finalText: "Observed speedup {{fact:N001}} holds across 3 seeds.",
            stopReason: "completed",
            turnsUsed: 4,
            toolCallsUsed: 4,
            deniedToolCalls: 0,
            promptTokens: 610,
            completionTokens: 190,
            totalTokens: 800,
            costCny: 0.02,
            toolTrace: [],
            epistemicReport: {
              mode: "grounded",
              passed: true,
              errorCount: 0,
              warningCount: 0,
              violations: [],
              sanitizedText: "Observed speedup {{fact:N001}} holds across 3 seeds.",
            },
          },
          plans,
        };
      }
      if (cmd === "agent_memories_list") return [];
      return undefined;
    });

    renderWithProviders(<WorkbenchExperimentPanel projectId={PROJECT_ID} />);

    // Create plan and bind SHA-256 fact chip N001 -> auto-inserts {{fact:N001}}
    fireEvent.click(await screen.findByTestId("experiment-new-plan-btn"));
    fireEvent.change(screen.getByTestId("experiment-title-input"), {
      target: { value: "Main Hopper Scaling & Block-Size Ablation" },
    });
    fireEvent.change(screen.getByTestId("experiment-hypothesis-input"), {
      target: { value: "H1" },
    });
    fireEvent.change(screen.getByTestId("experiment-baselines-input"), {
      target: { value: "FlashAttention-3\nRingAttention" },
    });
    fireEvent.change(screen.getByTestId("experiment-ablations-input"), {
      target: { value: "w/o dynamic routing gate" },
    });
    fireEvent.click(screen.getByTestId("experiment-fact-chip-N001"));
    expect(screen.getByTestId("experiment-interpretation-input")).toHaveValue("{{fact:N001}}");

    fireEvent.click(screen.getByTestId("experiment-save-btn"));
    expect(await screen.findByTestId("experiment-plan-card-exp_1")).toHaveTextContent(
      "Main Hopper Scaling & Block-Size Ablation",
    );
    expect(screen.getByTestId("experiment-bound-badge-exp_1-N001")).toHaveTextContent("2.41 x");

    // Run Experiment Analyst in grounded mode
    fireEvent.click(screen.getByTestId("run-experiment-analyst-btn"));
    expect(await screen.findByTestId("experiment-analyst-report")).toHaveTextContent(
      "holds across 3 seeds",
    );
    expect(analystInputs[0]?.epistemicMode).toBe("grounded");
  });

  it("ResearchProjectPage orchestrates 5-Stage Progressive Stepper, project-tab-* sync, EpistemicMode inspector, and AgentMemoryModal trigger", async () => {
    await i18n.changeLanguage("en-US");

    const project: ResearchProjectView = {
      id: PROJECT_ID,
      title: "Sparse Attention Lifecycle",
      description: "Full 5-stage scientific workflow",
      field: "Systems & ML",
      tags: ["attention"],
      status: "active",
      paperCount: 1,
      finishedCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    let charter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Can block-sparse kernels halve TTFT?",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: [],
      protocol: {},
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [project];
      if (cmd === "research_paper_list") return { items: [SAMPLE_PAPER], total: 1 };
      if (cmd === "research_artifacts_list") return [];
      if (cmd === "skill_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "research_charter_get") return charter;
      if (cmd === "research_charter_upsert") {
        const { input } = args as { input: Partial<ResearchCharter> };
        charter = { ...charter, ...input };
        return charter;
      }
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return [];
      if (cmd === "research_dataset_specs_list") return [];
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_experiment_plans_list") return [];
      if (cmd === "research_manuscript_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "agent_memories_list") return [];
      if (cmd === "research_validate_epistemic") {
        const { input } = args as { input: { mode: "exploration" | "grounded"; text: string } };
        return {
          mode: input.mode,
          passed: false,
          errorCount: 1,
          warningCount: 0,
          violations: [
            {
              code: "fabricated_identifier_in_exploration",
              severity: "error",
              message: "DOI 10.9999/fake.2026 was not found in project records",
            },
          ],
          sanitizedText: "[Blocked Unverified ID: 10.9999/fake.2026]",
        } satisfies EpistemicValidationReport;
      }
      return undefined;
    });

    renderWithProviders(<ResearchProjectPage />, {
      route: `/research/${PROJECT_ID}`,
      path: "/research/:projectId",
    });

    expect(await screen.findByTestId("research-stage-nav")).toBeInTheDocument();
    // Stage 1 defaults to exploration mode
    expect(screen.getByTestId("research-stage-1")).toHaveAttribute("data-active", "true");
    expect(screen.getByTestId("epistemic-mode-switcher")).toHaveAttribute(
      "data-mode",
      "exploration",
    );

    // Stage 3 -> Dataset Curation (WorkbenchDatasetPanel)
    fireEvent.click(screen.getByTestId("research-stage-3"));
    expect(await screen.findByTestId("workbench-dataset-panel")).toBeInTheDocument();
    expect(screen.getByTestId("research-stage-3")).toHaveAttribute("data-active", "true");

    // Stage 4 -> Experiments & Facts defaults to Grounded mode
    fireEvent.click(screen.getByTestId("research-stage-4"));
    expect(await screen.findByTestId("workbench-experiment-panel")).toBeInTheDocument();
    expect(screen.getByTestId("epistemic-mode-switcher")).toHaveAttribute("data-mode", "grounded");

    // Clicking legacy project-tab-review auto-syncs parent Stage 2!
    fireEvent.click(screen.getByTestId("project-tab-review"));
    expect(await screen.findByTestId("project-review-tab")).toBeInTheDocument();
    expect(screen.getByTestId("research-stage-2")).toHaveAttribute("data-active", "true");

    // Epistemic Dual-Track manual switch persists to charter & Inspector validates prose
    fireEvent.click(screen.getByTestId("epistemic-mode-grounded"));
    await waitFor(() => expect(charter.epistemicMode).toBe("grounded"));

    fireEvent.click(screen.getByTestId("epistemic-inspector-trigger"));
    expect(await screen.findByTestId("epistemic-inspector-popover")).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("epistemic-validate-input"), {
      target: { value: "See 10.9999/fake.2026 for proof." },
    });
    fireEvent.click(screen.getByTestId("epistemic-validate-btn"));
    expect(
      await screen.findByTestId("epistemic-violation-fabricated_identifier_in_exploration"),
    ).toBeInTheDocument();
    expect(screen.getByTestId("epistemic-validation-report")).toHaveTextContent(
      "[Blocked Unverified ID: 10.9999/fake.2026]",
    );

    // Scoped Project Memories button opens AgentMemoryModal scoped to research_project
    fireEvent.click(screen.getByTestId("project-memories-trigger"));
    expect(await screen.findByTestId("agent-memory-modal")).toBeInTheDocument();
  });

  it("WorkbenchManuscriptPanel opt-in lint query fires 0 calls on mount, auto-refreshes after invalidation once enabled, and runPolishMutation refreshes researchClaimAudits + lint", async () => {
    await i18n.changeLanguage("en-US");

    let sections: ManuscriptSection[] = [
      {
        id: "sec_1",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "results",
        title: "Results",
        outline: [],
        draftMd: "[claim:C1] Accuracy reaches {{fact:N001}}.",
        glossary: {},
        version: 1,
        status: "audited",
        updatedAt: 1700000000000,
      },
    ];
    let audits: ClaimAudit[] = [
      {
        id: "aud_1",
        projectId: PROJECT_ID,
        sectionId: "sec_1",
        claimCode: "C1",
        claimText: "Accuracy reaches {{fact:N001}}.",
        claimHash: "1111222233334444",
        evidenceLinks: ["fact:N001"],
        auditStatus: "supported",
        auditorNote: "Verified against N001.",
        reviewItems: [],
        updatedAt: 1700000000000,
      },
    ];
    let factImported = false;
    let lintCalls = 0;

    mockIPC((cmd) => {
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return audits;
      if (cmd === "research_manuscript_lint") {
        lintCalls += 1;
        return {
          projectId: PROJECT_ID,
          targetVenue: "neurips",
          sectionCount: 1,
          errorCount: factImported ? 0 : 1,
          warningCount: 0,
          infoCount: 0,
          issues: factImported
            ? []
            : [
                {
                  severity: "error",
                  code: "unresolved_fact_code",
                  sectionId: "sec_1",
                  sectionTitle: "Results",
                  line: 1,
                  message: "Fact {{fact:N001}} is not registered yet",
                  snippet: "{{fact:N001}}",
                },
              ],
        } satisfies ManuscriptLintReport;
      }
      if (cmd === "research_polish_manuscript_section") {
        const polished = "[claim:C1] Empirical accuracy attains {{fact:N001}}.";
        sections = [{ ...sections[0], draftMd: polished, version: 2, status: "draft" }];
        // Rust resets polished section claims to unverified
        audits = [{ ...audits[0], claimText: polished, auditStatus: "unverified" }];
        return {
          applied: true,
          retriesUsed: 0,
          section: sections[0],
          originalText: "[claim:C1] Accuracy reaches {{fact:N001}}.",
          candidateText: polished,
          invariants: {
            passed: true,
            beforeCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 1,
              claimMarkers: 1,
              mathFormulas: 0,
              numericTokens: 0,
            },
            afterCounts: {
              chunkCitations: 0,
              bibCitations: 0,
              factMarkers: 1,
              claimMarkers: 1,
              mathFormulas: 0,
              numericTokens: 0,
            },
            violations: [],
          },
          violations: [],
          promptTokens: 80,
          completionTokens: 30,
          costCny: 0.002,
        };
      }
      if (cmd === "research_manuscript_compile_artifact") {
        return {
          summary: {
            id: "art_compiled_1",
            courseId: null,
            materialId: null,
            planId: null,
            taskId: null,
            skillId: "ks.research.manuscript",
            stage: "research",
            outputType: "document",
            title: "Compiled",
            outLang: "en-US",
            detailTier: null,
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
          contentMd: "## Results",
          metadataJson: "{}",
          citations: {},
        };
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    // Mount bare without MemoryRouter to also verify router-safe WorkbenchDeepLinkScope fallback
    const { container } = render(
      <QueryClientProvider client={qc}>
        <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />
      </QueryClientProvider>,
    );

    await screen.findByTestId("claim-verdict-C1");
    expect(screen.getByTestId("claim-verdict-C1")).toHaveTextContent("Supported");
    expect(container.querySelectorAll("button button")).toHaveLength(0);

    // 1. Initial mount fires ZERO research_manuscript_lint IPC calls, even if invalidated before opt-in
    expect(lintCalls).toBe(0);
    await act(async () => {
      await invalidateResearchResultsMutation(qc, PROJECT_ID);
    });
    expect(lintCalls).toBe(0);

    // 2. Opt in by clicking Run Free Rust Linter -> 1 IPC call, renders unresolved_fact_code
    fireEvent.click(screen.getByTestId("run-rust-linter-btn"));
    await screen.findByTestId("lint-issue-unresolved_fact_code");
    expect(lintCalls).toBe(1);

    // 3. Upstream result_fact mutation invalidating ["researchManuscriptLint", projectId] auto-refreshes live lint report!
    factImported = true;
    await act(async () => {
      await invalidateResearchResultsMutation(qc, PROJECT_ID);
    });
    await waitFor(() => expect(lintCalls).toBe(2));
    expect(screen.queryByTestId("lint-issue-unresolved_fact_code")).not.toBeInTheDocument();

    // 4. Guarded Academic Polish invalidates ["researchClaimAudits", projectId] + ["researchManuscriptLint", projectId]
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByTestId("run-guarded-polish-btn"));
    await waitFor(() => {
      expect(screen.getByTestId("claim-verdict-C1")).toHaveTextContent("Unverified");
    });
    expect(lintCalls).toBe(3);
    const polishInvalidatedKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(polishInvalidatedKeys).toContainEqual(["researchClaimAudits", PROJECT_ID]);
    expect(polishInvalidatedKeys).toContainEqual(["researchManuscriptLint", PROJECT_ID]);

    // 5. Compile manuscript invalidates ["artifacts"] and ["homeDashboardSummary"]
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByTestId("export-venue-latex-btn"));
    await waitFor(() => {
      const compileKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
      expect(compileKeys).toContainEqual(["artifacts"]);
      expect(compileKeys).toContainEqual(["homeDashboardSummary"]);
    });
  });

  it("WorkbenchScoutPanel supports J/K & 1/2/3/4 PRISMA screening shortcuts with input/IME/modal suppression and Evidence -> Reading deep-link", async () => {
    await i18n.changeLanguage("en-US");

    let screenings: ResearchScreening[] = [
      {
        id: "scr_1",
        projectId: PROJECT_ID,
        paperId: SAMPLE_PAPER.id,
        externalId: "doi:10.48550/arxiv.2407.08608",
        title: "FlashAttention-3: Fast Attention",
        authors: ["Jay Shah", "Tri Dao"],
        year: 2024,
        venue: "NeurIPS",
        queryProvenance: "openalex:attention",
        stage: "candidate",
        reason: "Candidate 1",
        decidedBy: "agent",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
      {
        id: "scr_2",
        projectId: PROJECT_ID,
        paperId: null,
        externalId: "doi:10.1000/cand2",
        title: "Candidate Two",
        authors: ["Alice"],
        year: 2023,
        venue: "ICML",
        queryProvenance: "openalex:attention",
        stage: "candidate",
        reason: "Candidate 2",
        decidedBy: "agent",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
      {
        id: "scr_3",
        projectId: PROJECT_ID,
        paperId: null,
        externalId: "doi:10.1000/cand3",
        title: "Candidate Three",
        authors: ["Carol"],
        year: 2025,
        venue: "ICLR",
        queryProvenance: "openalex:attention",
        stage: "candidate",
        reason: "Candidate 3",
        decidedBy: "agent",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    const evidence: PaperEvidence[] = [
      {
        id: "ev_1",
        projectId: PROJECT_ID,
        paperId: SAMPLE_PAPER.id,
        problem: "Long-context attention latency",
        method: "Warp-specialized kernels",
        assumptions: null,
        datasets: "LongBench",
        baselines: "FA-2",
        metrics: [],
        limitations: null,
        riskOfBias: null,
        verifiedByHuman: true,
        updatedAt: 1700000000000,
      },
    ];
    const decidedCalls: Array<Array<{ screeningId: string; stage: string }>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_screening_list") return screenings;
      if (cmd === "research_evidence_list") return evidence;
      if (cmd === "task_list") return [];
      if (cmd === "research_screening_decide") {
        const { input } = args as {
          input: { decisions: Array<{ screeningId: string; stage: ScreeningStage }> };
        };
        decidedCalls.push(input.decisions);
        for (const d of input.decisions) {
          screenings = screenings.map((s) =>
            s.id === d.screeningId ? { ...s, stage: d.stage, decidedBy: "human" } : s,
          );
        }
        return screenings;
      }
      return undefined;
    });

    function LocationProbe() {
      const loc = useLocation();
      return <div data-testid="router-search-probe">{loc.search}</div>;
    }

    const { container } = renderWithProviders(
      <>
        <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[SAMPLE_PAPER]} />
        <LocationProbe />
      </>,
      { route: `/research/${PROJECT_ID}?tab=scout`, path: "/research/:projectId" },
    );

    await screen.findByTestId("scout-shortcut-legend");
    expect(container.querySelectorAll("button button")).toHaveLength(0);
    expect(screen.getByTestId("screening-row-scr_1")).toHaveAttribute(
      "data-active-screening",
      "true",
    );

    // 1. Press '1' -> scr_1 marked ta_in; 'j' moves focus to scr_2; '2' marks scr_2 ta_out
    fireEvent.keyDown(window, { key: "1" });
    await waitFor(() =>
      expect(decidedCalls).toContainEqual([
        expect.objectContaining({ screeningId: "scr_1", stage: "ta_in" }),
      ]),
    );

    fireEvent.keyDown(window, { key: "j" });
    expect(screen.getByTestId("screening-row-scr_2")).toHaveAttribute(
      "data-active-screening",
      "true",
    );

    fireEvent.keyDown(window, { key: "2" });
    await waitFor(() =>
      expect(decidedCalls).toContainEqual([
        expect.objectContaining({ screeningId: "scr_2", stage: "ta_out" }),
      ]),
    );

    // 2. ArrowDown moves to scr_3 -> '3' marks ft_in -> '4' marks ft_out
    fireEvent.keyDown(window, { key: "ArrowDown" });
    expect(screen.getByTestId("screening-row-scr_3")).toHaveAttribute(
      "data-active-screening",
      "true",
    );
    fireEvent.keyDown(window, { key: "3" });
    await waitFor(() =>
      expect(decidedCalls).toContainEqual([
        expect.objectContaining({ screeningId: "scr_3", stage: "ft_in" }),
      ]),
    );
    fireEvent.keyDown(window, { key: "4" });
    await waitFor(() =>
      expect(decidedCalls).toContainEqual([
        expect.objectContaining({ screeningId: "scr_3", stage: "ft_out" }),
      ]),
    );

    // 3. Guard checks: shortcuts inside <input>, IME composing, or open [role="dialog"] MUST be ignored
    const countBeforeGuards = decidedCalls.length;
    const promptInput = screen.getByTestId("scout-custom-prompt-input");
    fireEvent.keyDown(promptInput, { key: "1" });
    fireEvent.keyDown(window, { key: "1", isComposing: true, keyCode: 229 });

    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    document.body.appendChild(modal);
    fireEvent.keyDown(window, { key: "1" });
    modal.remove();
    expect(decidedCalls).toHaveLength(countBeforeGuards);

    // 4. Evidence row Deep Read button navigates to ?tab=reading&paperId=paper_1
    fireEvent.click(screen.getByTestId(`evidence-deep-read-${SAMPLE_PAPER.id}`));
    expect(screen.getByTestId("router-search-probe")).toHaveTextContent(
      `?tab=reading&paperId=${SAMPLE_PAPER.id}`,
    );
  });

  it("WorkbenchManuscriptPanel supports Ctrl+S save inside textarea, Ctrl+Shift+L lint shortcut, and Lint/Claim click-to-jump", async () => {
    await i18n.changeLanguage("en-US");

    let sections: ManuscriptSection[] = [
      {
        id: "sec_intro",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "intro",
        title: "Introduction",
        outline: [],
        draftMd: "Intro paragraph.",
        glossary: {},
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
      {
        id: "sec_exp",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 1,
        slug: "experiments",
        title: "Experiments",
        outline: [],
        draftMd: "Setup line 1.\n[claim:C2] Latency drops to {{fact:N001}} ms.\nConclusion line 3.",
        glossary: {},
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
      {
        id: "sec_locked",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 2,
        slug: "conclusion",
        title: "Conclusion",
        outline: [],
        draftMd: "Locked final conclusion.",
        glossary: {},
        version: 2,
        status: "locked",
        updatedAt: 1700000000000,
      },
    ];
    const audits: ClaimAudit[] = [
      {
        id: "aud_c2",
        projectId: PROJECT_ID,
        sectionId: "sec_exp",
        claimCode: "C2",
        claimText: "Latency drops to {{fact:N001}} ms.",
        claimHash: "aaaa1111bbbb2222",
        evidenceLinks: ["fact:N001"],
        auditStatus: "overclaimed",
        auditorNote: "Check charter scope.",
        reviewItems: [],
        updatedAt: 1700000000000,
      },
    ];
    const savedDrafts: string[] = [];
    let lintCalls = 0;

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return audits;
      if (cmd === "research_manuscript_upsert") {
        const { input } = args as { input: { id?: string; draftMd?: string } };
        savedDrafts.push(input.draftMd ?? "");
        sections = sections.map((s) =>
          s.id === input.id
            ? { ...s, draftMd: input.draftMd ?? s.draftMd, version: s.version + 1 }
            : s,
        );
        return sections.find((s) => s.id === input.id) ?? sections[0];
      }
      if (cmd === "research_manuscript_lint") {
        lintCalls += 1;
        return {
          projectId: PROJECT_ID,
          targetVenue: "neurips",
          sectionCount: 2,
          errorCount: 1,
          warningCount: 0,
          infoCount: 0,
          issues: [
            {
              severity: "error",
              code: "unbound_metric_literal",
              sectionId: "sec_exp",
              sectionTitle: "Experiments",
              line: 2,
              message: "Check line 2 metric binding",
              snippet: "{{fact:N001}}",
            },
          ],
        } satisfies ManuscriptLintReport;
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />,
    );

    const textarea = (await screen.findByDisplayValue("Intro paragraph.")) as HTMLTextAreaElement;
    expect(screen.getByTestId("manuscript-save-kbd")).toBeInTheDocument();
    expect(screen.getByTestId("manuscript-lint-kbd")).toBeInTheDocument();

    // 0. Pressing Ctrl+S on a clean (!isDirty) section still suppresses browser Save As without invoking manuscriptUpsert
    const cleanSaveAllowed = fireEvent.keyDown(textarea, { key: "s", ctrlKey: true });
    expect(cleanSaveAllowed).toBe(false);
    expect(savedDrafts).toHaveLength(0);

    // 1. Type inside section-draft-textarea and press Ctrl+S -> prevents default & saves section
    fireEvent.change(textarea, { target: { value: "Updated intro via Ctrl+S." } });
    const saveAllowed = fireEvent.keyDown(textarea, { key: "s", ctrlKey: true });
    expect(saveAllowed).toBe(false); // defaultPrevented === true
    await waitFor(() => expect(savedDrafts).toEqual(["Updated intro via Ctrl+S."]));

    // Pressing Ctrl+S again right after save (!isDirty) or on a clean locked section MUST NOT invoke manuscriptUpsert
    fireEvent.keyDown(textarea, { key: "s", ctrlKey: true });
    expect(savedDrafts).toHaveLength(1);

    fireEvent.click(screen.getByTestId("section-tree-item-sec_locked"));
    const lockedTextarea = (await screen.findByDisplayValue(
      "Locked final conclusion.",
    )) as HTMLTextAreaElement;
    const lockedSaveAllowed = fireEvent.keyDown(lockedTextarea, { key: "s", ctrlKey: true });
    expect(lockedSaveAllowed).toBe(false);
    expect(savedDrafts).toHaveLength(1);

    // Switch back to sec_intro for remaining checks
    fireEvent.click(screen.getByTestId("section-tree-item-sec_intro"));
    const activeIntroTextarea = (await screen.findByDisplayValue(
      "Updated intro via Ctrl+S.",
    )) as HTMLTextAreaElement;

    // Suppressed while modal overlay is open or IME composing
    const modal = document.createElement("div");
    modal.setAttribute("aria-modal", "true");
    document.body.appendChild(modal);
    fireEvent.keyDown(activeIntroTextarea, { key: "s", ctrlKey: true });
    modal.remove();
    fireEvent.keyDown(activeIntroTextarea, {
      key: "s",
      ctrlKey: true,
      isComposing: true,
      keyCode: 229,
    });
    expect(savedDrafts).toHaveLength(1);

    // 2. Press Ctrl+Shift+L inside textarea -> triggers opt-in Manuscript Lint
    const lintAllowed = fireEvent.keyDown(textarea, {
      key: "L",
      ctrlKey: true,
      shiftKey: true,
    });
    expect(lintAllowed).toBe(false);
    await screen.findByTestId("lint-issue-unbound_metric_literal");
    expect(lintCalls).toBe(1);

    // 3. Click Jump to Line 2 on Lint Issue -> switches to sec_exp and selects line 2 snippet
    fireEvent.click(screen.getByTestId("lint-jump-unbound_metric_literal"));
    const expTextarea = (await screen.findByTestId(
      "section-draft-textarea",
    )) as HTMLTextAreaElement;
    await waitFor(() => expect(expTextarea.value).toContain("[claim:C2]"));
    expect(document.activeElement).toBe(expTextarea);
    expect(
      expTextarea.value.slice(expTextarea.selectionStart, expTextarea.selectionEnd),
    ).toBe("{{fact:N001}}");

    // 4. Switch back to sec_intro, then click Locate Claim on Claim Audit C2 -> jumps to sec_exp & selects [claim:C2]
    fireEvent.click(screen.getByTestId("section-tree-item-sec_intro"));
    await screen.findByDisplayValue("Updated intro via Ctrl+S.");
    fireEvent.click(screen.getByTestId("claim-locate-C2"));
    const jumpedTextarea = (await screen.findByTestId(
      "section-draft-textarea",
    )) as HTMLTextAreaElement;
    await waitFor(() => expect(jumpedTextarea.value).toContain("[claim:C2]"));
    expect(
      jumpedTextarea.value.slice(jumpedTextarea.selectionStart, jumpedTextarea.selectionEnd),
    ).toBe("[claim:C2]");
  });
});
