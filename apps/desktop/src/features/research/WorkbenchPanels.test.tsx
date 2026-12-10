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

    await screen.findByTestId("polish-invariant-passed-badge");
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
});
