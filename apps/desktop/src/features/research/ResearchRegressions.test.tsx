import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MaterialReaderPage } from "@/features/reader/MaterialReaderPage";
import i18n from "@/i18n";
import {
  api,
  type ArtifactSummary,
  type CitationGraphViewData,
  type Material,
  type PaperView,
  type ResearchProjectView,
} from "@/lib/ipc";
import { materialAnnotationsApi } from "@/lib/materialAnnotationsIpc";
import type {
  ClaimAudit,
  ManuscriptSection,
  PaperEvidence,
  ResearchCharter,
  ResultFact,
  WorkbenchTaskView,
} from "@/lib/researchWorkbenchIpc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import {
  CitationGraphView,
  computeCitationEdgePath,
  truncateSvgNodeTitle,
} from "./CitationGraphView";
import {
  CompareMatrixView,
  compareMatrixCells,
  extractComparableNumber,
} from "./CompareMatrixView";
import { PaperImportModal } from "./PaperImportModal";
import { ResearchProjectPapersTab } from "./project/ResearchProjectPapersTab";
import { ResearchProjectReadingTab } from "./project/ResearchProjectReadingTab";
import { ReproChecklistPanel } from "./ReproChecklistPanel";
import { ResearchPage } from "./ResearchPage";
import { ResearchProjectPage } from "./ResearchProjectPage";
import { WorkbenchDatasetPanel } from "./WorkbenchDatasetPanel";
import { WorkbenchManuscriptPanel } from "./WorkbenchManuscriptPanel";
import { WorkbenchResultsPanel } from "./WorkbenchResultsPanel";
import { WorkbenchScoutPanel } from "./WorkbenchScoutPanel";

const PROJECT_ID = "proj_reg_w2s8";

const BASE_PAPER: PaperView = {
  id: "paper_1",
  title: "FlashAttention-3: Fast Attention",
  authors: ["Jay Shah", "Tri Dao"],
  abstractText: "Fast Hopper attention.",
  year: 2024,
  venue: "NeurIPS",
  doi: "10.48550/arxiv.2407.08608",
  arxivId: "2407.08608",
  openalexId: null,
  s2Id: null,
  url: "https://arxiv.org/abs/2407.08608",
  pdfUrl: "https://arxiv.org/pdf/2407.08608.pdf",
  isOpenAccess: true,
  citationCount: 420,
  referenceCount: 45,
  bibtexRaw: null,
  materialId: "mat_fa3",
  materialParseStatus: "ready",
  readStatus: "finished",
  rating: 5,
  tags: ["attention"],
  tldrJson: null,
  reproChecklistJson: null,
  sourceProvider: "arxiv",
  projectIds: [PROJECT_ID],
  projectRoles: { [PROJECT_ID]: "core" },
  noteCount: 1,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

const SAMPLE_TASK: WorkbenchTaskView = {
  id: "task_reg_1",
  kind: "agent",
  skillId: "literature-scout",
  scopeKind: "research_project",
  scopeId: PROJECT_ID,
  title: "Literature Scout",
  status: "awaiting_approval",
  totalSteps: 2,
  completedSteps: 1,
  progressPct: 50,
  actualPromptTokens: 120,
  actualCompletionTokens: 60,
  actualCostCny: 0.01,
  errorCode: null,
  errorMessage: null,
  artifactId: null,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

describe("W2-S8 Research Workbench & Hub Regressions", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.restoreAllMocks();
    vi.clearAllMocks();
    useTutorDrawerStore.setState({
      isOpen: false,
      selectedSessionId: null,
      draftPrompt: "",
      context: {
        scopeType: "global",
        scopeId: null,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        page: null,
        sectionTitle: null,
        selectionText: null,
        label: null,
      },
    });
    await i18n.changeLanguage("en-US");
  });

  it("P0-7 & Dual-Track: consumes autoRunScoutToken once across tab remounts and defaults Stage 4/5 to grounded even after charter saves exploration", async () => {
    await i18n.changeLanguage("en-US");

    const project: ResearchProjectView = {
      id: PROJECT_ID,
      title: "Lifecycle Regression",
      description: "Test token consumption and dual-track stage defaults",
      field: "Systems",
      tags: [],
      status: "active",
      paperCount: 1,
      finishedCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    const charter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Can sparse kernels halve TTFT?",
      subQuestions: [],
      scopeIn: null,
      scopeOut: null,
      screeningCriteria: {},
      hypotheses: [],
      protocol: {},
      targetVenue: "acl",
      status: "draft",
      epistemicMode: "exploration",
      updatedAt: 1700000000000,
    };

    let scoutRunCount = 0;

    mockIPC((cmd) => {
      if (cmd === "research_project_list") return [project];
      if (cmd === "research_paper_list") return { items: [BASE_PAPER], total: 1 };
      if (cmd === "research_artifacts_list") return [];
      if (cmd === "skill_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "research_charter_get") return charter;
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return [];
      if (cmd === "research_dataset_specs_list") return [];
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_experiment_plans_list") return [];
      if (cmd === "research_manuscript_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "research_run_literature_scout") {
        scoutRunCount += 1;
        return {
          task: SAMPLE_TASK,
          outcome: {
            agentId: "literature-scout",
            text: "Found candidates.",
            finalText: "Found candidates.",
            stopReason: "completed",
            turnsUsed: 1,
            toolCallsUsed: 1,
            deniedToolCalls: 0,
            promptTokens: 100,
            completionTokens: 50,
            totalTokens: 150,
            costCny: 0.01,
            toolTrace: [],
          },
          candidates: [],
        };
      }
      return undefined;
    });

    renderWithProviders(<ResearchProjectPage />, {
      route: `/research/${PROJECT_ID}`,
      path: "/research/:projectId",
    });

    await screen.findByTestId("research-stage-nav");

    // 1-click launch Scout from Stage 1 -> runs Scout once
    fireEvent.click(screen.getByTestId("stage-launch-agent-btn"));
    await screen.findByTestId("workbench-scout-panel");
    await waitFor(() => expect(scoutRunCount).toBe(1));

    // Switch away to Papers tab (unmounts Scout) and return to Scout tab -> MUST NOT re-run Scout!
    fireEvent.click(screen.getByTestId("project-tab-papers"));
    await screen.findByTestId("project-papers-tab");
    fireEvent.click(screen.getByTestId("project-tab-scout"));
    await screen.findByTestId("workbench-scout-panel");
    expect(scoutRunCount).toBe(1);

    // Stage 4 & Stage 5 automatically default to "grounded" despite charter.epistemicMode === "exploration"
    fireEvent.click(screen.getByTestId("research-stage-4"));
    await screen.findByTestId("workbench-experiment-panel");
    expect(screen.getByTestId("epistemic-mode-switcher")).toHaveAttribute("data-mode", "grounded");

    fireEvent.click(screen.getByTestId("research-stage-5"));
    await screen.findByTestId("workbench-manuscript-panel");
    expect(screen.getByTestId("epistemic-mode-switcher")).toHaveAttribute("data-mode", "grounded");
  });

  it("P0-8: WorkbenchManuscriptPanel preserves dirty draft across background refetches and gates dirty switch & section delete with ConfirmModal", async () => {
    await i18n.changeLanguage("en-US");

    let sections: ManuscriptSection[] = [
      {
        id: "sec_1",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "intro",
        title: "Introduction",
        outline: [],
        draftMd: "Server original intro.",
        glossary: { FA3: "FlashAttention-3" },
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
      {
        id: "sec_2",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 1,
        slug: "methods",
        title: "Methods",
        outline: [],
        draftMd: "Server methods body.",
        glossary: {},
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
    ];
    const deletedSectionIds: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_manuscript_list") {
        return sections.map((s) => ({ ...s, glossary: { ...s.glossary } }));
      }
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "research_manuscript_delete") {
        const { sectionId } = args as { sectionId: string };
        deletedSectionIds.push(sectionId);
        sections = sections.filter((s) => s.id !== sectionId);
        return { deleted: true };
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <WorkbenchManuscriptPanel projectId={PROJECT_ID} onExportCompiledArtifact={vi.fn()} />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const textarea = await screen.findByDisplayValue("Server original intro.");
    fireEvent.change(textarea, { target: { value: "Unsaved local draft prose" } });
    fireEvent.change(screen.getByTestId("section-title-input"), {
      target: { value: "Edited Intro Title" },
    });

    // Background refetch returns fresh object references with old server values -> dirty edits MUST survive
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["researchManuscript", PROJECT_ID] });
    });
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue("Unsaved local draft prose");
    expect(screen.getByTestId("section-title-input")).toHaveValue("Edited Intro Title");

    // Switching to sec_2 while dirty opens ConfirmModal; cancelling keeps unsaved edits
    fireEvent.click(screen.getByTestId("section-tree-item-sec_2"));
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    expect(screen.getByTestId("section-draft-textarea")).toHaveValue("Unsaved local draft prose");

    // Confirming discard switches cleanly to sec_2
    fireEvent.click(screen.getByTestId("section-tree-item-sec_2"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    expect(await screen.findByDisplayValue("Server methods body.")).toBeInTheDocument();

    // Deleting a section requires ConfirmModal confirmation
    fireEvent.click(screen.getByTestId("delete-section-sec_2"));
    expect(deletedSectionIds).toHaveLength(0);
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(deletedSectionIds).toEqual(["sec_2"]));
  });

  it("P0-9: WorkbenchResultsPanel preserves sourceFile, locator, and sha256 on edit and locks factCode read-only", async () => {
    await i18n.changeLanguage("en-US");

    const sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let facts: ResultFact[] = [
      {
        id: "fact_1",
        projectId: PROJECT_ID,
        factCode: "N001",
        metric: "Top-1 Accuracy",
        value: "94.2",
        uncertainty: "±0.3",
        unit: "%",
        condition: "ImageNet-1K",
        sourceFile: "eval_main.csv",
        locator: "row:1",
        sha256: sha,
        status: "observed",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    const upsertedInputs: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_result_facts_list") return facts;
      if (cmd === "research_result_facts_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        upsertedInputs.push(input);
        facts = [
          {
            ...facts[0],
            value: String(input.value ?? facts[0].value),
            sourceFile: (input.sourceFile as string | null) ?? null,
            locator: (input.locator as string | null) ?? null,
            sha256: (input.sha256 as string | null) ?? null,
          },
        ];
        return facts[0];
      }
      return undefined;
    });

    renderWithProviders(<WorkbenchResultsPanel projectId={PROJECT_ID} />);

    fireEvent.click(await screen.findByTestId("edit-fact-N001"));
    const codeInput = screen.getByTestId("fact-code-input") as HTMLInputElement;
    expect(codeInput.readOnly).toBe(true);

    // Attempt to mutate factCode while editing an existing fact -> remains locked to N001
    fireEvent.change(codeInput, { target: { value: "N999" } });
    expect(codeInput.value).toBe("N001");

    fireEvent.change(screen.getByTestId("fact-value-input"), { target: { value: "94.5" } });
    fireEvent.click(screen.getByTestId("fact-save-btn"));

    await waitFor(() => expect(upsertedInputs).toHaveLength(1));
    expect(upsertedInputs[0]).toMatchObject({
      id: "fact_1",
      factCode: "N001",
      value: "94.5",
      sourceFile: "eval_main.csv",
      locator: "row:1",
      sha256: sha,
    });
  });

  it("WorkbenchScoutPanel preserves PaperEvidence metrics & edits assumptions, keeps screeningCriteria extension keys, allows clearing RQ/scope, and renders Markdown via DocRenderer", async () => {
    await i18n.changeLanguage("en-US");

    let savedCharter: ResearchCharter = {
      projectId: PROJECT_ID,
      rq: "Legacy RQ to clear",
      subQuestions: [],
      scopeIn: "Legacy scope to clear",
      scopeOut: null,
      screeningCriteria: {
        inclusion: "Keep empirical benchmarks",
        minYear: 2022,
        customQualityGate: "peer-reviewed",
      },
      hypotheses: [],
      protocol: {},
      targetVenue: "neurips",
      status: "draft",
      updatedAt: 1700000000000,
    };

    const agentMetrics = [{ name: "TFLOPs/s", value: "740" }];
    let evidenceRows: PaperEvidence[] = [
      {
        id: "ev_1",
        projectId: PROJECT_ID,
        paperId: BASE_PAPER.id,
        problem: "Attention IO bottleneck",
        method: "Warp-specialized pingpong schedule",
        assumptions: "Hopper WGMMA + TMA",
        datasets: "LongBench",
        baselines: "FlashAttention-2",
        metrics: agentMetrics,
        limitations: "SM90 only",
        riskOfBias: "Low",
        verifiedByHuman: false,
        updatedAt: 1700000000000,
      },
    ];
    const charterPayloads: Array<Record<string, unknown>> = [];
    const evidencePayloads: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_charter_get") return savedCharter;
      if (cmd === "research_charter_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        charterPayloads.push(input);
        savedCharter = { ...savedCharter, ...input } as ResearchCharter;
        return savedCharter;
      }
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return evidenceRows;
      if (cmd === "task_list") return [];
      if (cmd === "research_evidence_upsert") {
        const { input } = args as { input: Record<string, unknown> };
        evidencePayloads.push(input);
        evidenceRows = [{ ...evidenceRows[0], ...(input as Partial<PaperEvidence>) }];
        return evidenceRows[0];
      }
      if (cmd === "research_run_design_advisor") {
        return {
          task: { ...SAMPLE_TASK, skillId: "research-design-advisor", status: "completed" },
          mode: "scoping",
          roleUsed: "main",
          outcome: {
            agentId: "research-design-advisor",
            text: "### Critique\nConsider $O(N)$ memory scaling.",
            finalText: "### Critique\nConsider $O(N)$ memory scaling.",
            stopReason: "completed",
            turnsUsed: 1,
            toolCallsUsed: 0,
            deniedToolCalls: 0,
            promptTokens: 50,
            completionTokens: 40,
            totalTokens: 90,
            costCny: 0.01,
            toolTrace: [],
          },
          charter: null,
          charterLocked: false,
          patchApplied: false,
          proposedPatch: null,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <WorkbenchScoutPanel projectId={PROJECT_ID} projectPapers={[BASE_PAPER]} />,
    );

    await screen.findByDisplayValue("Legacy RQ to clear");

    // Clear RQ & scopeIn and save -> preserves minYear & customQualityGate in screeningCriteria
    fireEvent.change(screen.getByTestId("charter-rq-input"), { target: { value: "" } });
    fireEvent.change(screen.getByDisplayValue("Legacy scope to clear"), { target: { value: "" } });
    fireEvent.click(screen.getByTestId("charter-save-btn"));

    await waitFor(() => expect(charterPayloads).toHaveLength(1));
    expect(charterPayloads[0].rq).toBe("");
    expect(charterPayloads[0].scopeIn).toBe("");
    expect(charterPayloads[0].screeningCriteria).toEqual({
      inclusion: "Keep empirical benchmarks",
      minYear: 2022,
      customQualityGate: "peer-reviewed",
    });

    // Edit evidence row: update assumptions while preserving agent-extracted metrics
    fireEvent.click(screen.getByTestId(`evidence-edit-${BASE_PAPER.id}`));
    const assumptionsInput = screen.getByTestId("evidence-assumptions-input") as HTMLInputElement;
    expect(assumptionsInput.value).toBe("Hopper WGMMA + TMA");
    fireEvent.change(assumptionsInput, { target: { value: "FP8 + Hopper TMA" } });
    fireEvent.click(screen.getByTestId("evidence-save-btn"));

    await waitFor(() => expect(evidencePayloads).toHaveLength(1));
    expect(evidencePayloads[0].assumptions).toBe("FP8 + Hopper TMA");
    expect(evidencePayloads[0].metrics).toEqual(agentMetrics);

    // Design Advisor output renders Markdown & KaTeX via DocRenderer
    fireEvent.click(screen.getByTestId("run-design-advisor-btn"));
    const critique = await screen.findByTestId("advisor-critique-text");
    expect(critique.querySelector("h3")).toHaveTextContent("Critique");
    expect(critique.querySelector(".katex")).not.toBeNull();
  });

  it("CompareMatrixView strips duplicate table, performs numeric/parameter sorting, and forwards targetVenue to ExportModal", async () => {
    await i18n.changeLanguage("en-US");

    expect(extractComparableNumber("92.4%")).toBe(92.4);
    expect(extractComparableNumber("7B")).toBe(7e9);
    expect(extractComparableNumber("500M")).toBe(5e8);
    expect(compareMatrixCells("500M", "7B")).toBeLessThan(0);
    expect(compareMatrixCells("88.1%", "100.0%")).toBeLessThan(0);

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: [],
        };
      }
      return undefined;
    });

    const summary: ArtifactSummary = {
      id: "art_cmp_1",
      courseId: null,
      materialId: null,
      planId: null,
      taskId: null,
      skillId: "ks.research.compare-matrix",
      stage: "research",
      outputType: "document",
      title: "Model Comparison",
      outLang: "en-US",
      detailTier: "standard",
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    const md = [
      "| Model | Accuracy | Params |",
      "|---|---|---|",
      "| Model-L | 92.4% | 70B |",
      "| Model-S | 88.1% | 500M |",
      "| Model-M | 100.0% | 7B |",
      "",
      "## Synthesis Notes",
      "Scaling law holds across tiers.",
    ].join("\n");

    renderWithProviders(
      <CompareMatrixView
        artifact={summary}
        contentMd={md}
        projectId={PROJECT_ID}
        targetVenue="acl"
      />,
    );

    const view = screen.getByTestId("compare-matrix-view");
    // Only ONE <table> is rendered (duplicate Markdown table stripped from DocRenderer below)
    expect(view.querySelectorAll("table")).toHaveLength(1);
    expect(view).toHaveTextContent("Synthesis Notes");

    // Sort by Accuracy ascending: 88.1% -> 92.4% -> 100.0%
    fireEvent.click(screen.getByRole("button", { name: "Accuracy" }));
    const accRows = Array.from(
      screen.getByTestId("compare-matrix-table").querySelectorAll("tbody tr"),
    ).map((tr) => tr.querySelectorAll("td")[1]?.textContent?.trim());
    expect(accRows).toEqual(["88.1%", "92.4%", "100.0%"]);

    // Sort by Params ascending: 500M -> 7B -> 70B
    fireEvent.click(screen.getByRole("button", { name: "Params" }));
    const paramRows = Array.from(
      screen.getByTestId("compare-matrix-table").querySelectorAll("tbody tr"),
    ).map((tr) => tr.querySelectorAll("td")[2]?.textContent?.trim());
    expect(paramRows).toEqual(["500M", "7B", "70B"]);

    // Open ExportModal -> LaTeX zip pre-selects charter's "acl" venue instead of hardcoded "neurips"
    fireEvent.click(screen.getByTestId("compare-matrix-export-doc-btn"));
    fireEvent.click(await screen.findByTestId("export-format-latex_zip"));
    expect(await screen.findByTestId("export-venue-acl")).toHaveAttribute("aria-pressed", "true");
  });

  it("CitationGraphView computes non-piercing reverse edge anchors, clips CJK titles, and opens Reader directly; ReproChecklistPanel renders evidenceCitation", async () => {
    await i18n.changeLanguage("en-US");

    // Right-to-left edge exits left side of source (x=300) and enters right side of target (x=28+200=228)
    const revPath = computeCitationEdgePath(
      { x: 300, y: 28, layer: 1 },
      { x: 28, y: 28, layer: 0 },
    );
    expect(revPath.startsWith("M 300 60")).toBe(true);
    expect(revPath.endsWith("228 60")).toBe(true);

    const truncatedCjk = truncateSvgNodeTitle("基于稀疏注意力机制的超长上下文大模型推理加速研究", 24);
    expect(truncatedCjk).toBe("基于稀疏注意力机制的超长…");

    const graph: CitationGraphViewData = {
      nodes: [
        {
          nodeId: "paper:paper_1",
          paperId: BASE_PAPER.id,
          externalId: "2407.08608",
          title: "基于稀疏注意力机制的超长上下文大模型推理加速研究",
          authors: ["Jay Shah"],
          year: 2024,
          doi: null,
          arxivId: "2407.08608",
          url: null,
          pdfUrl: null,
          abstractText: "Fast attention.",
          citationCount: 420,
          status: "in_library_pdf",
          hop: 0,
        },
      ],
      edges: [],
      cachedAt: 1700000000000,
    };

    mockIPC((cmd) => {
      if (cmd === "research_citation_graph_get") return graph;
      if (cmd === "chunks_resolve") return [];
      return undefined;
    });

    renderWithProviders(
      <div>
        <CitationGraphView projectId={PROJECT_ID} papers={[BASE_PAPER]} />
        <ReproChecklistPanel
          paper={{
            ...BASE_PAPER,
            reproChecklistJson: JSON.stringify([
              {
                id: "chk_1",
                category: "Code",
                item: "CUDA kernel source released",
                status: "present",
                checked: true,
                evidenceCitation: "Section 5.1, Appendix B",
              },
            ]),
          }}
        />
      </div>,
      {
        route: `/research/${PROJECT_ID}`,
        path: "/research/:projectId",
        extraRoutes: [
          <Route
            key="reader"
            path="/reader/:materialId"
            element={<div data-testid="reader-dest">Reader Opened</div>}
          />,
        ],
      },
    );

    const svg = await screen.findByTestId("citation-graph-svg");
    expect(svg.querySelectorAll("clipPath").length).toBe(1);
    expect(screen.getByTestId("repro-evidence-chk_1")).toHaveTextContent(
      "Section 5.1, Appendix B",
    );

    fireEvent.click(within(svg).getByTestId("cg-node-paper:paper_1"));
    fireEvent.click(await screen.findByTestId("cg-open-reader-btn"));
    expect(await screen.findByTestId("reader-dest")).toBeInTheDocument();
  });

  it("ResearchPage surfaces projectError inside modal with Escape close, debounces library search by 250ms, and WorkbenchDatasetPanel keeps <details> open while typing", async () => {
    await i18n.changeLanguage("en-US");

    const searchCalls: Array<string | null> = [];
    mockIPC((cmd, args) => {
      if (cmd === "research_s2_key_status") return { hasKey: false };
      if (cmd === "research_project_list") return [];
      if (cmd === "research_paper_list") {
        const filter = (args as { filter?: { search?: string | null } }).filter;
        searchCalls.push(filter?.search ?? null);
        return { items: [BASE_PAPER], total: 1 };
      }
      if (cmd === "research_project_upsert") {
        throw new Error("Duplicate project title");
      }
      if (cmd === "research_dataset_specs_list") return [];
      return undefined;
    });

    const { unmount } = renderWithProviders(<ResearchPage />, {
      route: "/research?tab=library",
      path: "/research",
    });

    await screen.findByTestId("library-paper-paper_1");
    searchCalls.length = 0;

    // Rapid keystrokes only trigger a single debounced backend search
    const searchInput = screen.getByTestId("library-search-input");
    fireEvent.change(searchInput, { target: { value: "F" } });
    fireEvent.change(searchInput, { target: { value: "Fl" } });
    fireEvent.change(searchInput, { target: { value: "Flash" } });
    expect(searchCalls).toHaveLength(0);
    await waitFor(() => expect(searchCalls).toEqual(["Flash"]));

    // Project modal displays error inside dialog and closes via Escape
    fireEvent.click(screen.getByTestId("research-project-create-btn"));
    await screen.findByTestId("research-project-modal");
    fireEvent.change(screen.getByTestId("research-project-title-input"), {
      target: { value: "My Project" },
    });
    fireEvent.click(screen.getByTestId("research-project-save-btn"));
    expect(await screen.findByTestId("research-project-modal-error")).toHaveTextContent(
      "Duplicate project title",
    );

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("research-project-modal")).not.toBeInTheDocument(),
    );
    unmount();

    // WorkbenchDatasetPanel <details> stays open across input re-renders
    renderWithProviders(<WorkbenchDatasetPanel projectId={PROJECT_ID} />);
    fireEvent.click(await screen.findByTestId("dataset-new-spec-btn"));
    const toggle = screen.getByTestId("dataset-advanced-toggle");
    const detailsEl = toggle.closest("details")!;
    expect(detailsEl.open).toBe(false);

    fireEvent.click(toggle);
    expect(detailsEl.open).toBe(true);

    // Typing in main field or filling & clearing advanced field does NOT collapse <details>
    fireEvent.change(screen.getByTestId("dataset-name-input"), { target: { value: "Bench-V1" } });
    expect(detailsEl.open).toBe(true);
    fireEvent.change(screen.getByTestId("dataset-rubric-input"), { target: { value: "Rubric" } });
    fireEvent.change(screen.getByTestId("dataset-rubric-input"), { target: { value: "" } });
    expect(detailsEl.open).toBe(true);
  });

  it("Phase 3 Zotero inspect/collection/notes import and citation export includeNotes + Zotero offline push fallback", async () => {
    await i18n.changeLanguage("en-US");

    const zoteroScanPayloads: Array<Record<string, unknown>> = [];
    const citationExportPayloads: Array<Record<string, unknown>> = [];
    const zoteroPushPayloads: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [];
      if (cmd === "research_paper_list") return { items: [BASE_PAPER], total: 1 };
      if (cmd === "research_s2_key_status") return { configured: false };
      if (cmd === "settings_get") {
        return {
          uiLang: "en-US",
          outputLang: null,
          theme: "light",
          roles: {},
          zoteroDataDir: null,
        };
      }
      if (cmd === "settings_set") return undefined;
      if (cmd === "research_zotero_inspect") {
        return {
          detectedDir: "C:\\Users\\demo\\Zotero",
          activeDir: "C:\\Users\\demo\\Zotero",
          valid: true,
          collections: [
            {
              id: 42,
              key: "COL42",
              name: "Attention",
              parentId: 1,
              fullPath: "NLP / Attention",
              itemCount: 3,
            },
          ],
        };
      }
      if (cmd === "research_zotero_scan_import") {
        const { input } = args as { input: Record<string, unknown> };
        zoteroScanPayloads.push(input);
        return {
          importedCount: 1,
          deduplicatedCount: 0,
          pdfImportedCount: 0,
          skippedCount: 0,
          papers: [BASE_PAPER],
          warnings: [],
        };
      }
      if (cmd === "research_citations_export") {
        const { input } = args as { input: Record<string, unknown> };
        citationExportPayloads.push(input);
        return {
          format: input.format,
          content: input.includeNotes
            ? "@article{shah2024flash,\n  annote = {Fast Hopper attention.},\n}"
            : "@article{shah2024flash,\n  title = {FlashAttention-3},\n}",
          count: 1,
        };
      }
      if (cmd === "research_zotero_push_papers") {
        const { input } = args as { input: Record<string, unknown> };
        zoteroPushPayloads.push(input);
        return {
          pushedCount: 0,
          connectorReachable: false,
          fallbackRis: "TY  - JOUR\nTI  - FlashAttention-3\nER  -",
        };
      }
      return undefined;
    });

    // 1. PaperImportModal Zotero tab: auto-detect, select collection, toggle notes
    const { unmount } = renderWithProviders(
      <PaperImportModal isOpen onClose={vi.fn()} defaultTab="zotero" />,
    );
    await screen.findByTestId("paper-import-zotero-detected");
    expect(screen.getByTestId("paper-import-zotero-dir-input")).toHaveValue(
      "C:\\Users\\demo\\Zotero",
    );
    fireEvent.change(screen.getByTestId("paper-import-zotero-collection-select"), {
      target: { value: "42" },
    });
    expect(screen.getByTestId("paper-import-zotero-import-notes")).toBeChecked();
    fireEvent.click(screen.getByTestId("paper-import-zotero-submit"));
    await waitFor(() => expect(zoteroScanPayloads).toHaveLength(1));
    expect(zoteroScanPayloads[0]).toMatchObject({
      zoteroDir: "C:\\Users\\demo\\Zotero",
      collectionId: 42,
      importNotes: true,
    });
    unmount();

    // 2. ResearchPage Citation Export modal: toggle includeNotes & push to offline Zotero
    renderWithProviders(<ResearchPage />, { route: "/research?tab=library", path: "/research" });
    const paperCard = await screen.findByTestId("library-paper-paper_1");
    fireEvent.click(within(paperCard).getByRole("checkbox"));
    fireEvent.click(screen.getByTestId("library-export-citations-btn"));
    await screen.findByTestId("citation-export-modal");

    fireEvent.click(screen.getByTestId("citation-export-include-notes"));
    await waitFor(() =>
      expect(screen.getByTestId("citation-export-preview")).toHaveValue(
        "@article{shah2024flash,\n  annote = {Fast Hopper attention.},\n}",
      ),
    );
    expect(citationExportPayloads.some((p) => p.includeNotes === true)).toBe(true);

    fireEvent.click(screen.getByTestId("citation-export-push-zotero-btn"));
    const zStatus = await screen.findByTestId("citation-export-zotero-status");
    expect(zStatus).toHaveTextContent("127.0.0.1:23119");
    expect(screen.getByTestId("citation-export-zotero-save-ris-btn")).toBeInTheDocument();
    expect(zoteroPushPayloads).toEqual([{ paperIds: ["paper_1"], includeNotes: true }]);
  });

  it("Slice 3: sanitizes unsafe URL schemes on search/import, flags rejected Zotero directory inspect, and surfaces citation export errors", async () => {
    await i18n.changeLanguage("en-US");

    const createdInputs: Array<Record<string, unknown>> = [];
    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [];
      if (cmd === "research_paper_list") return { items: [BASE_PAPER], total: 1 };
      if (cmd === "research_s2_key_status") return { hasKey: false };
      if (cmd === "research_zotero_inspect") {
        const { zoteroDir } = (args as { zoteroDir?: string | null }) ?? {};
        if (zoteroDir === "C:\\evil\\symlink-zotero") {
          throw new Error("Zotero import failed: Rejected symlinked zotero.sqlite");
        }
        return {
          detectedDir: null,
          activeDir: null,
          valid: false,
          collections: [],
        };
      }
      if (cmd === "research_paper_search") {
        return {
          results: [
            {
              externalId: "adv_hit_1",
              sourceProvider: "openalex",
              sources: ["openalex"],
              title: "Adversarial Link Paper",
              authors: ["Eve Mallory"],
              abstractText: null,
              year: 2025,
              venue: "SecConf",
              doi: null,
              arxivId: null,
              openalexId: "W1",
              s2Id: null,
              url: "javascript:alert(1)",
              pdfUrl: "https://user:secret@example.com/evil.pdf",
              isOpenAccess: true,
              citationCount: 0,
              referenceCount: 0,
              bibtexRaw: null,
              inLibraryPaperId: null,
            },
          ],
          providerStatuses: [],
        };
      }
      if (cmd === "research_paper_create") {
        const { input } = args as { input: Record<string, unknown> };
        createdInputs.push(input);
        return {
          ...BASE_PAPER,
          id: `created_${createdInputs.length}`,
          url: (input.url as string | null) ?? null,
          pdfUrl: (input.pdfUrl as string | null) ?? null,
        };
      }
      if (cmd === "research_citations_export") {
        throw new Error("outputPath must not use reserved Windows device name: CON.bib");
      }
      return undefined;
    });

    // 1. PaperImportModal flags rejected Zotero dir & strips unsafe URLs on search import
    const { unmount } = renderWithProviders(
      <PaperImportModal isOpen onClose={vi.fn()} defaultTab="zotero" />,
    );
    fireEvent.change(screen.getByTestId("paper-import-zotero-dir-input"), {
      target: { value: "C:\\evil\\symlink-zotero" },
    });
    expect(await screen.findByTestId("paper-import-zotero-invalid")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("paper-import-tab-search"));
    fireEvent.change(screen.getByTestId("paper-import-search-input"), {
      target: { value: "adversarial" },
    });
    fireEvent.click(screen.getByTestId("paper-import-search-submit"));
    fireEvent.click(await screen.findByTestId("paper-import-hit-btn-adv_hit_1"));
    await waitFor(() => expect(createdInputs).toHaveLength(1));
    expect(createdInputs[0].url).toBeNull();
    expect(createdInputs[0].pdfUrl).toBeNull();
    unmount();

    // 2. ResearchPage hides unsafe external/PDF buttons, strips URLs on bookmark, and surfaces citation export errors
    renderWithProviders(<ResearchPage />, { route: "/research?tab=search", path: "/research" });
    fireEvent.change(screen.getByTestId("research-search-input"), {
      target: { value: "adversarial" },
    });
    fireEvent.click(screen.getByTestId("research-search-submit"));
    await screen.findByTestId("search-result-adv_hit_1");
    expect(screen.queryByTestId("search-ingest-adv_hit_1")).not.toBeInTheDocument();
    expect(screen.queryByTestId("search-external-adv_hit_1")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("search-bookmark-adv_hit_1"));
    await waitFor(() => expect(createdInputs).toHaveLength(2));
    expect(createdInputs[1].url).toBeNull();
    expect(createdInputs[1].pdfUrl).toBeNull();

    fireEvent.click(screen.getByTestId("research-tab-library"));
    const card = await screen.findByTestId("library-paper-paper_1");
    fireEvent.click(within(card).getByRole("checkbox"));
    fireEvent.click(screen.getByTestId("library-export-citations-btn"));
    expect(await screen.findByTestId("citation-export-error")).toHaveTextContent("CON.bib");
  });

  it("Cross-Stage Deep-Links: Manuscript Claim Audit jumps to ?tab=results&fact=N001 (auto-highlighting & clearing focus) and hands off to Experiments & Charter", async () => {
    await i18n.changeLanguage("en-US");

    const project: ResearchProjectView = {
      id: PROJECT_ID,
      title: "Cross-Stage Deep-Link Flow",
      description: "Verify Manuscript -> Results (?fact=N001) -> Experiments & Scout handoffs",
      field: "Systems",
      tags: [],
      status: "active",
      paperCount: 1,
      finishedCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    const sections: ManuscriptSection[] = [
      {
        id: "sec_res",
        projectId: PROJECT_ID,
        parentId: null,
        ord: 0,
        slug: "results",
        title: "Results",
        outline: [],
        draftMd: "[claim:C1] Throughput reaches {{fact:N001}}.",
        glossary: {},
        version: 1,
        status: "draft",
        updatedAt: 1700000000000,
      },
    ];

    const facts: ResultFact[] = [
      {
        id: "fact_n001",
        projectId: PROJECT_ID,
        factCode: "N001",
        metric: "Throughput",
        value: "1840",
        uncertainty: "±20",
        unit: "tok/s",
        condition: "H100 FP8",
        sourceFile: "bench.csv",
        locator: "row:1",
        sha256: "deadbeefcafebabe",
        status: "observed",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];

    const audits: ClaimAudit[] = [
      {
        id: "aud_c1",
        projectId: PROJECT_ID,
        sectionId: "sec_res",
        claimCode: "C1",
        claimText: "Throughput reaches {{fact:N001}}.",
        claimHash: "abcd1234ef567890",
        evidenceLinks: ["fact:N001"],
        auditStatus: "unsupported",
        auditorNote: "Verify N001 condition against charter scope.",
        reviewItems: [],
        updatedAt: 1700000000000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "research_project_list") return [project];
      if (cmd === "research_paper_list") return { items: [BASE_PAPER], total: 1 };
      if (cmd === "research_artifacts_list") return [];
      if (cmd === "skill_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_screening_list") return [];
      if (cmd === "research_evidence_list") return [];
      if (cmd === "research_dataset_specs_list") return [];
      if (cmd === "research_result_facts_list") return facts;
      if (cmd === "research_experiment_plans_list") return [];
      if (cmd === "research_manuscript_list") return sections;
      if (cmd === "research_claim_audits_list") return audits;
      return undefined;
    });

    renderWithProviders(<ResearchProjectPage />, {
      route: `/research/${PROJECT_ID}?tab=manuscript`,
      path: "/research/:projectId",
    });

    await screen.findByTestId("claim-audit-C1");

    // 1. Click Inspect Fact N001 on Claim Audit C1 -> switches to Results tab with N001 highlighted
    fireEvent.click(screen.getByTestId("claim-open-fact-C1-N001"));
    expect(await screen.findByTestId("results-focused-fact-banner")).toHaveTextContent("N001");
    expect(screen.getByTestId("fact-row-N001")).toHaveAttribute("data-focused-fact", "true");

    // 2. Click Bind in Experiments on N001 -> switches to Experiments tab with N001 pre-bound on new plan
    fireEvent.click(screen.getByTestId("bind-fact-experiment-N001"));
    expect(await screen.findByTestId("experiment-focused-fact-banner")).toHaveTextContent("N001");
    fireEvent.click(screen.getByTestId("experiment-new-plan-btn"));
    expect(screen.getByTestId("experiment-interpretation-input")).toHaveValue("{{fact:N001}}");
    fireEvent.click(screen.getByTestId("experiment-clear-fact-focus-btn"));
    expect(screen.queryByTestId("experiment-focused-fact-banner")).not.toBeInTheDocument();

    // 3. Return to Manuscript and click Open Charter on unsupported Claim Audit C1 -> switches to Scout tab
    fireEvent.click(screen.getByTestId("research-stage-5"));
    await screen.findByTestId("claim-open-scout-C1");
    fireEvent.click(screen.getByTestId("claim-open-scout-C1"));
    expect(await screen.findByTestId("workbench-scout-panel")).toBeInTheDocument();
  });

  it("propagates ?projectId= from ResearchProjectPapersTab and ResearchProjectReadingTab into MaterialReaderPage openTutor context", async () => {
    const sharedPaperMat: Material = {
      id: "m_shared_paper",
      courseId: "__research_library__",
      kind: "md",
      title: "SharedAttention.md",
      filePath: "/tmp/shared-attention.md",
      sha256: "abc",
      pageCount: 3,
      parseStatus: "ready",
      lang: "en-US",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const sharedPaper: PaperView = {
      id: "paper_shared",
      materialId: "m_shared_paper",
      materialParseStatus: "ready",
      title: "Shared Attention Paper",
      authors: ["Ashish Vaswani"],
      year: 2017,
      venue: "NeurIPS",
      abstractText: "Transformers across dual projects",
      doi: null,
      arxivId: "1706.03762",
      s2Id: null,
      openalexId: null,
      url: null,
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 1000,
      referenceCount: 40,
      bibtexRaw: null,
      tags: [],
      readStatus: "reading",
      rating: 0,
      tldrJson: null,
      reproChecklistJson: null,
      sourceProvider: "arxiv",
      projectIds: ["proj_A", "proj_B"],
      noteCount: 0,
      createdAt: 1000,
      updatedAt: 1000,
    };

    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: sharedPaperMat,
      sections: [
        {
          id: "sec_intro",
          materialId: "m_shared_paper",
          parentId: null,
          ord: 0,
          level: 1,
          title: "Introduction",
          pageStart: 1,
          pageEnd: 2,
        },
      ],
      textContent: "Scaled dot-product attention computes compatibility weights.",
      slideImages: [],
    });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "researchPaperGetByMaterial").mockResolvedValue(sharedPaper);
    vi.spyOn(api, "researchNoteList").mockResolvedValue([]);
    vi.spyOn(materialAnnotationsApi, "list").mockResolvedValue([
      {
        id: "ann_shared_1",
        materialId: "m_shared_paper",
        page: 1,
        kind: "highlight",
        color: "amber",
        quoteText: "Scaled dot-product attention",
        noteText: "Check project A framing",
        rectsJson: null,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);

    // 1. Verify ResearchProjectReadingTab links to /reader/:materialId?projectId=proj_B
    const readingView = renderWithProviders(
      <ResearchProjectReadingTab
        projectId="proj_B"
        projectPapers={[sharedPaper]}
        readingPaper={sharedPaper}
        readingDetail="standard"
        readingAddons={[]}
        readingArtifacts={[]}
        effectiveSelectedArtifactId={null}
        activeArtifactDetail={undefined}
        startingSkill={null}
        onReadingPaperIdChange={() => {}}
        onReadingDetailChange={() => {}}
        onReadingAddonsChange={() => {}}
        onSelectArtifact={() => {}}
        onRunSkill={() => {}}
        onOpenExportModal={() => {}}
      />,
      { route: "/research/proj_B", path: "/research/:projectId" },
    );
    expect(screen.getByTestId("reading-open-reader-link")).toHaveAttribute(
      "href",
      "/reader/m_shared_paper?projectId=proj_B",
    );
    readingView.unmount();

    // 2. Navigate from ResearchProjectPapersTab (proj_A) -> Open Reader -> MaterialReaderPage
    renderWithProviders(
      <ResearchProjectPapersTab
        projectId="proj_A"
        projectPapers={[sharedPaper]}
        availableToAdd={[]}
        addLibraryPaperId=""
        addRole="core"
        paperRoles={{ paper_shared: "core" }}
        isAddingPaper={false}
        ingestingPaperId={null}
        onAddLibraryPaperIdChange={() => {}}
        onAddRoleChange={() => {}}
        onAddPaper={() => {}}
        onRemovePaper={() => {}}
        onIngestPaperPdf={() => {}}
      />,
      {
        route: "/research/proj_A",
        path: "/research/:projectId",
        extraRoutes: [
          <Route key="reader" path="/reader/:materialId" element={<MaterialReaderPage />} />,
        ],
      },
    );

    const openReaderLink = screen.getByRole("link");
    expect(openReaderLink).toHaveAttribute("href", "/reader/m_shared_paper?projectId=proj_A");
    fireEvent.click(openReaderLink);

    await screen.findByTestId("reader-tab-notes");
    fireEvent.click(screen.getByTestId("reader-ask-tutor-btn"));
    expect(useTutorDrawerStore.getState().context).toMatchObject({
      scopeType: "paper",
      scopeId: "paper_shared",
      paperProjectId: "proj_A",
      materialId: "m_shared_paper",
    });
  });
});
