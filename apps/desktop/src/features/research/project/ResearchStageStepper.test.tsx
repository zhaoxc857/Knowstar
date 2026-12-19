import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PaperNotesPanel } from "@/features/reader/PaperNotesPanel";
import { CitationGraphView } from "@/features/research/CitationGraphView";
import { PaperImportModal } from "@/features/research/PaperImportModal";
import { ResearchProjectPage } from "@/features/research/ResearchProjectPage";
import i18n from "@/i18n";
import type {
  ArtifactDetail,
  ArtifactSummary,
  CitationGraphViewData,
  PaperView,
  ResearchProjectView,
} from "@/lib/ipc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { ResearchStageStepper } from "./ResearchStageStepper";
import type { ResearchStageMeta } from "./types";

const SAMPLE_STAGES: readonly ResearchStageMeta[] = [
  {
    id: 1,
    num: "1",
    title: "Topic & Literature",
    short: "1. Topic & Literature",
    desc: "Papers & synthesis",
    kpi: "Papers 2 · PDFs 2",
    ctaLabel: "Launch Literature Scout",
    status: "completed",
  },
  {
    id: 2,
    num: "2",
    title: "Direction & Charter",
    short: "2. Direction & Charter",
    desc: "Charter & screening",
    kpi: "Charter Locked",
    ctaLabel: "Launch Design Advisor",
    status: "completed",
  },
  {
    id: 3,
    num: "3",
    title: "Dataset Curation",
    short: "3. Dataset Curation",
    desc: "Dataset specs",
    kpi: "Datasets 0/1 Validated",
    ctaLabel: "Launch Dataset Architect",
    status: "in_progress",
  },
  {
    id: 4,
    num: "4",
    title: "Experiments & Facts",
    short: "4. Experiments & Facts",
    desc: "Experiments & facts",
    kpi: "Observed Facts 0 · Plans 0",
    ctaLabel: "Launch Experiment Analyst",
    status: "pending",
  },
  {
    id: 5,
    num: "5",
    title: "Manuscript & Audit",
    short: "5. Manuscript & Audit",
    desc: "Manuscript drafting",
    kpi: "Verified Claims 0/0",
    ctaLabel: "Run Claim Auditor",
    status: "pending",
  },
];

describe("ResearchStageStepper", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.clearAllMocks();
    await i18n.changeLanguage("en-US");
  });

  it("renders 5-stage completion progress indicators and toggles collapsible secondary tabs while preserving all project-tab-* IDs", async () => {
    await i18n.changeLanguage("en-US");
    const onSelectStage = vi.fn();
    const onSelectTab = vi.fn();

    renderWithProviders(
      <ResearchStageStepper
        stages={SAMPLE_STAGES}
        activeStage={1}
        activeTab="papers"
        epistemicMode="exploration"
        epistemicInspectorOpen={false}
        epistemicQuickText=""
        lastEpistemicReport={null}
        isValidatingEpistemic={false}
        onSelectStage={onSelectStage}
        onSelectTab={onSelectTab}
        onSwitchEpistemicMode={vi.fn()}
        onToggleEpistemicInspector={vi.fn()}
        onCloseEpistemicInspector={vi.fn()}
        onEpistemicQuickTextChange={vi.fn()}
        onValidateEpistemic={vi.fn()}
        onLaunchStageAgent={vi.fn()}
      />,
    );

    expect(screen.getByTestId("research-stepper-progress")).toHaveTextContent(
      "Stage Progress: 2 / 5 completed",
    );
    expect(screen.getByTestId("research-stepper-progress")).toHaveTextContent("40%");
    expect(screen.getByTestId("research-stage-1")).toHaveAttribute("data-completed", "true");
    expect(screen.getByTestId("research-stage-2")).toHaveAttribute("data-completed", "true");
    expect(screen.getByTestId("research-stage-3")).toHaveAttribute("data-status", "in_progress");
    expect(screen.getByTestId("research-stage-4")).toHaveAttribute("data-status", "pending");

    // Secondary tabs start collapsed visually, while all 10 project-tab-* buttons stay mounted in DOM
    const secondary = screen.getByTestId("research-stepper-secondary-tabs");
    expect(secondary).toHaveAttribute("data-expanded", "false");
    expect(screen.getByTestId("project-tab-manuscript")).toBeInTheDocument();

    // Toggling expands secondary tabs
    const toggle = screen.getByTestId("research-stepper-toggle-secondary-tabs");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(secondary).toHaveAttribute("data-expanded", "true");

    // Clicking a secondary tab still dispatches onSelectTab cleanly
    fireEvent.click(screen.getByTestId("project-tab-manuscript"));
    expect(onSelectTab).toHaveBeenCalledWith("manuscript");
    expect(screen.queryByTestId("project-tab-badge-scout")).toBeNull();
  });

  it("renders non-breaking live artifact and blackboard sub-badges across stage tabs when counts are positive", async () => {
    await i18n.changeLanguage("en-US");

    renderWithProviders(
      <ResearchStageStepper
        stages={SAMPLE_STAGES}
        activeStage={1}
        activeTab="papers"
        epistemicMode="exploration"
        epistemicInspectorOpen={false}
        epistemicQuickText=""
        lastEpistemicReport={null}
        isValidatingEpistemic={false}
        liveCounts={{
          evidenceRowsCount: 4,
          synthesisDocsCount: 2,
          awaitingTriageCount: 5,
          reviewDocsCount: 1,
          frozenDatasetsCount: 3,
          manuscriptSectionsCount: 6,
        }}
        stageSecondaryMeta={{ 2: "PRISMA Active" }}
        onSelectStage={vi.fn()}
        onSelectTab={vi.fn()}
        onSwitchEpistemicMode={vi.fn()}
        onToggleEpistemicInspector={vi.fn()}
        onCloseEpistemicInspector={vi.fn()}
        onEpistemicQuickTextChange={vi.fn()}
        onValidateEpistemic={vi.fn()}
        onLaunchStageAgent={vi.fn()}
      />,
    );

    expect(screen.getByTestId("project-tab-badge-reading")).toHaveTextContent("Evidence 4");
    expect(screen.getByTestId("project-tab-badge-synthesis")).toHaveTextContent("Synthesis 2");
    expect(screen.getByTestId("project-tab-badge-scout")).toHaveTextContent("Triage 5");
    expect(screen.getByTestId("project-tab-badge-review")).toHaveTextContent("Reviews 1");
    expect(screen.getByTestId("project-tab-badge-datasets")).toHaveTextContent("Frozen 3");
    expect(screen.getByTestId("project-tab-badge-manuscript")).toHaveTextContent("Sections 6");
    expect(screen.getByTestId("research-stage-secondary-2")).toHaveTextContent("PRISMA Active");
  });

  it("hydrates cross-stage URL deep-links (?tab=reading&paperId, ?tab=synthesis&artifact) and executes 1-click handoffs across Papers, Graph, and Notes", async () => {
    await i18n.changeLanguage("en-US");

    const project: ResearchProjectView = {
      id: "proj_deep",
      title: "Deep Link Project",
      description: null,
      field: "AI",
      tags: [],
      status: "active",
      paperCount: 2,
      finishedCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const paper1: PaperView = {
      id: "p_alpha",
      materialId: "mat_alpha",
      materialParseStatus: "ready",
      title: "Alpha Paper",
      authors: ["Alice"],
      abstractText: null,
      year: 2023,
      venue: "ICLR",
      doi: null,
      arxivId: null,
      openalexId: null,
      s2Id: null,
      url: "https://example.org/alpha",
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 10,
      referenceCount: 5,
      bibtexRaw: null,
      readStatus: "finished",
      rating: 4,
      tags: [],
      tldrJson: null,
      reproChecklistJson: null,
      sourceProvider: "arxiv",
      projectIds: ["proj_deep"],
      projectRoles: { proj_deep: "core" },
      noteCount: 1,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const paper2: PaperView = {
      ...paper1,
      id: "p_beta",
      materialId: null,
      materialParseStatus: null,
      title: "Beta Target Paper",
      authors: ["Bob"],
      year: 2024,
      venue: "NeurIPS",
    };

    const synthArt1: ArtifactSummary = {
      id: "art_lit_1",
      courseId: null,
      materialId: null,
      planId: null,
      taskId: null,
      skillId: "ks.research.literature-review",
      stage: "research",
      outputType: "document",
      title: "First Literature Review",
      outLang: "en-US",
      detailTier: "standard",
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const synthArt2: ArtifactSummary = {
      ...synthArt1,
      id: "art_lit_2",
      title: "Deep-Linked Second Review",
    };
    const detailsById: Record<string, ArtifactDetail> = {
      art_lit_1: {
        summary: synthArt1,
        contentMd: "First review body.",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      },
      art_lit_2: {
        summary: synthArt2,
        contentMd: "Second deep-linked review body.",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      },
    };

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [project];
      if (cmd === "research_paper_list") return { items: [paper1, paper2], total: 2 };
      if (cmd === "research_artifacts_list") return [synthArt1, synthArt2];
      if (cmd === "artifact_get") {
        const { artifactId, id } = args as { artifactId?: string; id?: string };
        return detailsById[artifactId ?? id ?? ""] ?? null;
      }
      if (cmd === "research_citations_export") {
        return { format: "gbt7714", content: "BIB", count: 2 };
      }
      if (cmd === "skill_list") return [];
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_screening_list") {
        return [
          {
            id: "sc_1",
            projectId: "proj_deep",
            paperId: null,
            externalId: "ax1",
            title: "Candidate",
            authors: [],
            year: 2024,
            venue: null,
            queryProvenance: null,
            stage: "candidate",
            reason: null,
            decidedBy: "agent",
            createdAt: 1,
            updatedAt: 1,
          },
        ];
      }
      if (cmd === "research_evidence_list") return [];
      if (cmd === "research_dataset_specs_list") return [];
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_experiment_plans_list") return [];
      if (cmd === "research_manuscript_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      return undefined;
    });

    // 1. Deep-link directly to ?tab=reading&paperId=p_beta selects p_beta automatically
    const { unmount } = renderWithProviders(<ResearchProjectPage />, {
      route: "/research/proj_deep?tab=reading&paperId=p_beta",
      path: "/research/:projectId",
    });

    const readingSelect = (await screen.findByTestId("reading-paper-select")) as HTMLSelectElement;
    await waitFor(() => expect(readingSelect.value).toBe("p_beta"));
    expect(screen.getByTestId("project-tab-badge-scout")).toHaveTextContent("Triage 1");
    expect(screen.getByTestId("project-tab-badge-synthesis")).toHaveTextContent("Synthesis 2");

    // Handoff from Reading -> Papers Pool highlights p_beta card, then 1-click Peer Review selects p_beta
    fireEvent.click(screen.getByTestId("reading-handoff-papers-pool"));
    const betaCard = await screen.findByTestId("project-paper-p_beta");
    expect(betaCard).toHaveAttribute("data-focused", "true");

    fireEvent.click(within(betaCard).getByTestId("project-paper-peer-review-p_beta"));
    const reviewSelect = (await screen.findByTestId("review-paper-select")) as HTMLSelectElement;
    expect(reviewSelect.value).toBe("p_beta");
    unmount();

    // 2. Deep-link to ?tab=synthesis&artifact=art_lit_2 selects the second artifact automatically
    const { unmount: unmountSynth } = renderWithProviders(<ResearchProjectPage />, {
      route: "/research/proj_deep?tab=synthesis&artifact=art_lit_2",
      path: "/research/:projectId",
    });
    const viewer = await screen.findByTestId("synthesis-review-viewer");
    expect(viewer).toHaveTextContent("Deep-Linked Second Review");
    expect(viewer).toHaveTextContent("Second deep-linked review body.");
    unmountSynth();

    // 3. CitationGraphView & PaperNotesPanel 1-click jump to Project Reading (?tab=reading&paperId=...)
    const graph: CitationGraphViewData = {
      nodes: [
        {
          nodeId: "paper:p_alpha",
          paperId: "p_alpha",
          externalId: "ext_alpha",
          title: "Alpha Paper",
          authors: ["Alice"],
          year: 2023,
          doi: null,
          arxivId: null,
          url: null,
          pdfUrl: null,
          abstractText: null,
          citationCount: 10,
          status: "finished",
          hop: 0,
        },
      ],
      edges: [],
      cachedAt: 1700000000000,
    };

    mockIPC((cmd) => {
      if (cmd === "research_citation_graph_get") return graph;
      if (cmd === "research_note_list") return [];
      if (cmd === "research_note_upsert") {
        return {
          id: "n_1",
          paperId: "p_alpha",
          pageNumber: 1,
          quoteText: null,
          contentMd: "Saved note",
          noteKind: "insight",
          createdAt: 1,
          updatedAt: 1,
        };
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invSpy = vi.spyOn(qc, "invalidateQueries");
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/reader/mat_alpha"]}>
          <Routes>
            <Route
              path="/reader/:materialId"
              element={
                <div>
                  <CitationGraphView projectId="proj_deep" papers={[paper1]} />
                  <PaperNotesPanel paper={paper1} currentPage={2} onJumpToPage={vi.fn()} />
                </div>
              }
            />
            <Route
              path="/research/:projectId"
              element={<div data-testid="project-reading-dest">Project Reading Dest</div>}
            />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const openProjLink = await screen.findByTestId("paper-notes-open-project-reading-link");
    expect(openProjLink.getAttribute("href")).toContain(
      "/research/proj_deep?tab=reading&paperId=p_alpha",
    );

    // Saving a note invalidates closed-loop keys including ["researchPaper", "p_alpha"] and ["synthesisBibPreview"]
    fireEvent.click(screen.getByTestId("paper-notes-add-btn"));
    fireEvent.change(screen.getByTestId("paper-note-content-input"), {
      target: { value: "Key observation" },
    });
    fireEvent.click(screen.getByTestId("paper-note-save-btn"));
    await waitFor(() => {
      const keys = invSpy.mock.calls.map((c) => c[0]?.queryKey);
      expect(keys).toContainEqual(["paperNotes", "p_alpha"]);
      expect(keys).toContainEqual(["researchPaper", "p_alpha"]);
      expect(keys).toContainEqual(["researchPaperByMaterial", "mat_alpha"]);
      expect(keys).toContainEqual(["synthesisBibPreview"]);
    });

    // CitationGraphView 1-click Deep Read handoff navigates to project reading
    fireEvent.click(await screen.findByTestId("cg-deep-read-project-btn"));
    expect(await screen.findByTestId("project-reading-dest")).toBeInTheDocument();
  });

  it("supports Ctrl/Cmd+Enter quick import in PaperImportModal with visible <kbd> badge and blocks IME composition", async () => {
    await i18n.changeLanguage("en-US");
    const identifierCalls: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [];
      if (cmd === "research_paper_import_by_identifier") {
        const { identifier } = args as { identifier: string };
        identifierCalls.push(identifier);
        return {
          id: "paper_quick_1",
          materialId: null,
          materialParseStatus: null,
          title: "Quick Imported Paper",
          authors: ["Ada Lovelace"],
          abstractText: null,
          year: 2025,
          venue: "ICML",
          doi: identifier,
          arxivId: null,
          openalexId: null,
          s2Id: null,
          url: null,
          pdfUrl: null,
          isOpenAccess: false,
          citationCount: 0,
          referenceCount: 0,
          bibtexRaw: null,
          readStatus: "unread",
          rating: 0,
          tags: [],
          tldrJson: null,
          reproChecklistJson: null,
          sourceProvider: "crossref",
          projectIds: [],
          projectRoles: {},
          noteCount: 0,
          createdAt: 1,
          updatedAt: 1,
        } satisfies PaperView;
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invSpy = vi.spyOn(qc, "invalidateQueries");
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <PaperImportModal isOpen onClose={vi.fn()} />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    expect(screen.getByTestId("paper-import-shortcut-kbd")).toHaveTextContent("Ctrl/⌘+Enter");

    const input = screen.getByTestId("paper-import-identifier-input");

    // Empty input + Ctrl+Enter does nothing
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    expect(identifierCalls).toHaveLength(0);

    fireEvent.change(input, { target: { value: "10.48550/arXiv.2407.08608" } });

    // IME composition (keyCode 229 / isComposing) is strictly blocked
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true, isComposing: true, keyCode: 229 });
    expect(identifierCalls).toHaveLength(0);

    // Clean Ctrl+Enter submits exactly once and runs closed-loop invalidateResearchImportMutation
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(identifierCalls).toEqual(["10.48550/arXiv.2407.08608"]));
    expect(await screen.findByTestId("paper-import-single-success")).toHaveTextContent(
      "Quick Imported Paper",
    );

    const invalidatedKeys = invSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(invalidatedKeys).toContainEqual(["researchPapers"]);
    expect(invalidatedKeys).toContainEqual(["researchPaper"]);
    expect(invalidatedKeys).toContainEqual(["paperNotes"]);
    expect(invalidatedKeys).toContainEqual(["synthesisBibPreview"]);
    expect(invalidatedKeys).toContainEqual(["homeDashboardSummary"]);
  });
});
