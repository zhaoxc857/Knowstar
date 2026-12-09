import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { AcademicVenue, ArtifactSummary, PaperView } from "@/lib/ipc";
import type {
  ClaimAudit,
  ManuscriptLintReport,
  ManuscriptSection,
  PaperEvidence,
  ResearchCharter,
  ResearchScreening,
  ResultFact,
  WorkbenchTaskView,
} from "@/lib/researchWorkbenchIpc";
import { renderWithProviders } from "@/test/testUtils";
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
});
