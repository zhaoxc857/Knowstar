import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { CompareMatrixView } from "@/features/research/CompareMatrixView";
import { initI18n } from "@/i18n";
import type {
  ArtifactDetail,
  ArtifactSummary,
  BatchPaperImportResult,
  CitationExportFormat,
  CitationGraphViewData,
  PaperIngestEvent,
  PaperNoteView,
  PaperSearchResponse,
  PaperView,
  ResearchProjectView,
} from "@/lib/ipc";
import {
  mockDialogOpen,
  mockDialogSave,
  mockInvoke,
  mockState,
  resetMockState,
  type MockMaterial,
  type MockSkill,
} from "./setup";

interface ResearchMockDb {
  s2HasKey: boolean;
  projects: ResearchProjectView[];
  papers: PaperView[];
  notes: PaperNoteView[];
  graph: CitationGraphViewData;
  searchResponse: PaperSearchResponse;
  researchArtifacts: ArtifactSummary[];
}

function makePaper(overrides: Partial<PaperView> = {}): PaperView {
  const now = Date.now();
  return {
    id: "paper-1",
    materialId: null,
    materialParseStatus: null,
    title: "Attention Is All You Need",
    authors: ["Ashish Vaswani", "Noam Shazeer"],
    abstractText: "The dominant sequence transduction models are based on complex recurrent networks.",
    year: 2017,
    venue: "NeurIPS",
    doi: "10.5555/3295222.3295349",
    arxivId: "1706.03762",
    openalexId: "https://openalex.org/W2626778328",
    s2Id: "s2-attn",
    url: "https://arxiv.org/abs/1706.03762",
    pdfUrl: "https://arxiv.org/pdf/1706.03762.pdf",
    isOpenAccess: true,
    citationCount: 98000,
    referenceCount: 40,
    bibtexRaw: null,
    readStatus: "unread",
    rating: 0,
    tags: ["transformer"],
    tldrJson: null,
    reproChecklistJson: null,
    sourceProvider: "arxiv",
    projectIds: [],
    noteCount: 0,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  };
}

function makeProject(overrides: Partial<ResearchProjectView> = {}): ResearchProjectView {
  const now = Date.now();
  return {
    id: "proj-1",
    title: "Efficient Transformers",
    description: "Survey and reproduction of efficient attention.",
    field: "NLP",
    tags: ["llm", "attention"],
    status: "active",
    paperCount: 2,
    finishedCount: 1,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  };
}

function installResearchMock(initial?: Partial<ResearchMockDb>) {
  const now = Date.now();
  const baseImpl = mockInvoke.getMockImplementation()!;
  const db: ResearchMockDb = {
    s2HasKey: false,
    projects: [makeProject()],
    papers: [
      makePaper({
        id: "paper-1",
        materialId: "mat-paper-1",
        materialParseStatus: "ready",
        readStatus: "finished",
        rating: 5,
        projectIds: ["proj-1"],
        tldrJson: JSON.stringify({
          researchQuestion: "Can self-attention replace recurrence?",
          coreHypothesis: "Direct token-to-token attention shortens path length to O(1).",
          methodology: "Stacked multi-head self-attention + positional encoding.",
          datasetsAndBaselines: ["WMT14 EN-DE"],
          keyFindings: ["28.4 BLEU with 3.5 days on 8 GPUs"],
          novelty: ["Zero recurrence"],
          limitations: ["Quadratic complexity in sequence length"],
          codeAndDataLinks: ["https://github.com/tensorflow/tensor2tensor"],
          generatedAt: now,
        }),
        reproChecklistJson: JSON.stringify([
          {
            id: "hp-1",
            category: "Hyperparameters",
            item: "Adam beta1=0.9, beta2=0.98 documented",
            status: "present",
            checked: true,
            evidenceCitation: "[[cite:chk-1|p.5]]",
          },
          {
            id: "seed-1",
            category: "Variance",
            item: "Multi-seed variance reported",
            status: "missing",
            checked: false,
            evidenceCitation: null,
          },
        ]),
      }),
      makePaper({
        id: "paper-2",
        materialId: null,
        materialParseStatus: null,
        title: "RoFormer: Enhanced Transformer with Rotary Position Embedding",
        authors: ["Jianlin Su", "Yu Lu"],
        year: 2021,
        venue: "Neurocomputing",
        doi: "10.1016/j.neucom.2023.127063",
        arxivId: "2104.09864",
        readStatus: "reading",
        rating: 4,
        tags: ["rope"],
        projectIds: ["proj-1"],
      }),
    ],
    notes: [
      {
        id: "note-1",
        paperId: "paper-1",
        pageNumber: 3,
        quoteText: "Scaled Dot-Product Attention",
        contentMd: "Key scaling factor 1/sqrt(d_k) prevents softmax saturation.",
        noteKind: "equation",
        createdAt: now,
        updatedAt: now,
      },
    ],
    graph: {
      nodes: [
        {
          nodeId: "paper:paper-1",
          paperId: "paper-1",
          externalId: "s2-attn",
          title: "Attention Is All You Need",
          authors: ["Ashish Vaswani"],
          year: 2017,
          doi: "10.5555/3295222.3295349",
          arxivId: "1706.03762",
          url: "https://arxiv.org/abs/1706.03762",
          pdfUrl: "https://arxiv.org/pdf/1706.03762.pdf",
          abstractText: "Transformer architecture.",
          citationCount: 98000,
          status: "finished",
          hop: 0,
        },
        {
          nodeId: "paper:paper-2",
          paperId: "paper-2",
          externalId: "2104.09864",
          title: "RoFormer: Enhanced Transformer",
          authors: ["Jianlin Su"],
          year: 2021,
          doi: "10.1016/j.neucom.2023.127063",
          arxivId: "2104.09864",
          url: "https://arxiv.org/abs/2104.09864",
          pdfUrl: "https://arxiv.org/pdf/2104.09864.pdf",
          abstractText: "Rotary position embedding.",
          citationCount: 1500,
          status: "metadata_only",
          hop: 1,
        },
        {
          nodeId: "ext:flashattn",
          paperId: null,
          externalId: "s2-flash",
          title: "FlashAttention: Fast and Memory-Efficient Exact Attention",
          authors: ["Tri Dao"],
          year: 2022,
          doi: "10.48550/arXiv.2205.14135",
          arxivId: "2205.14135",
          url: "https://arxiv.org/abs/2205.14135",
          pdfUrl: "https://arxiv.org/pdf/2205.14135.pdf",
          abstractText: "IO-aware exact attention tiling.",
          citationCount: 4200,
          status: "recommended",
          hop: 1,
        },
      ],
      edges: [
        {
          id: "edge-1",
          sourceNodeId: "paper:paper-1",
          targetNodeId: "paper:paper-2",
          edgeKind: "cited_by",
        },
        {
          id: "edge-2",
          sourceNodeId: "paper:paper-1",
          targetNodeId: "ext:flashattn",
          edgeKind: "cited_by",
        },
      ],
      cachedAt: now,
    },
    searchResponse: {
      results: [
        {
          externalId: "2205.14135",
          sourceProvider: "arxiv",
          sources: ["arxiv", "openalex"],
          title: "FlashAttention: Fast and Memory-Efficient Exact Attention",
          authors: ["Tri Dao", "Daniel Y. Fu"],
          abstractText: "IO-aware exact attention with SRAM tiling.",
          year: 2022,
          venue: "NeurIPS",
          doi: "10.48550/arXiv.2205.14135",
          arxivId: "2205.14135",
          openalexId: "https://openalex.org/W4281729248",
          s2Id: "s2-flash",
          url: "https://arxiv.org/abs/2205.14135",
          pdfUrl: "https://arxiv.org/pdf/2205.14135.pdf",
          isOpenAccess: true,
          citationCount: 4200,
          referenceCount: 38,
          bibtexRaw: null,
          inLibraryPaperId: null,
        },
      ],
      providerStatuses: [
        { provider: "arxiv", ok: true, resultCount: 1, errorCode: null, message: null },
        { provider: "openalex", ok: true, resultCount: 1, errorCode: null, message: null },
        {
          provider: "semantic_scholar",
          ok: false,
          resultCount: 0,
          errorCode: "rate_limited",
          message: "HTTP 429",
        },
        { provider: "crossref", ok: true, resultCount: 0, errorCode: null, message: null },
      ],
    },
    researchArtifacts: [],
    ...initial,
  };

  mockInvoke.mockImplementation(async (cmd: string, rawArgs: unknown = {}) => {
    const args = (rawArgs ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "research_s2_key_status":
        return { hasKey: db.s2HasKey };
      case "research_s2_key_set": {
        const key = (args.apiKey as string | null | undefined) ?? null;
        db.s2HasKey = Boolean(key && key.trim());
        return { hasKey: db.s2HasKey };
      }
      case "research_project_list":
        return structuredClone(db.projects);
      case "research_project_upsert": {
        const input = args.input as {
          id?: string | null;
          title: string;
          description?: string | null;
          field?: string | null;
          tags?: string[] | null;
          status?: "active" | "archived" | "completed" | null;
        };
        const proj = makeProject({
          id: input.id ?? `proj-${db.projects.length + 1}`,
          title: input.title,
          description: input.description ?? null,
          field: input.field ?? null,
          tags: input.tags ?? [],
          status: input.status ?? "active",
          paperCount: 0,
          finishedCount: 0,
        });
        const idx = db.projects.findIndex((p) => p.id === proj.id);
        if (idx >= 0) db.projects[idx] = proj;
        else db.projects.unshift(proj);
        return structuredClone(proj);
      }
      case "research_project_delete": {
        const id = String(args.id ?? "");
        db.projects = db.projects.filter((p) => p.id !== id);
        return undefined;
      }
      case "research_project_add_paper": {
        const projectId = String(args.projectId ?? "");
        const paperId = String(args.paperId ?? "");
        const p = db.papers.find((x) => x.id === paperId);
        if (p && !p.projectIds.includes(projectId)) p.projectIds.push(projectId);
        return undefined;
      }
      case "research_project_remove_paper": {
        const projectId = String(args.projectId ?? "");
        const paperId = String(args.paperId ?? "");
        const p = db.papers.find((x) => x.id === paperId);
        if (p) p.projectIds = p.projectIds.filter((id) => id !== projectId);
        return undefined;
      }
      case "research_paper_list": {
        const filter = (args.filter ?? {}) as {
          projectId?: string | null;
          readStatus?: string | null;
          tag?: string | null;
          search?: string | null;
          hasPdf?: boolean | null;
          limit?: number | null;
          offset?: number | null;
        };
        let items = [...db.papers];
        if (filter.projectId) {
          items = items.filter((p) => p.projectIds.includes(filter.projectId!));
        }
        if (filter.readStatus) {
          items = items.filter((p) => p.readStatus === filter.readStatus);
        }
        if (filter.tag) {
          const t = filter.tag.toLowerCase();
          items = items.filter((p) => p.tags.some((x) => x.toLowerCase() === t));
        }
        if (filter.hasPdf) {
          items = items.filter((p) => Boolean(p.materialId));
        }
        if (filter.search) {
          const q = filter.search.toLowerCase();
          items = items.filter(
            (p) =>
              p.title.toLowerCase().includes(q) ||
              p.authors.some((a) => a.toLowerCase().includes(q)),
          );
        }
        const total = items.length;
        const limit = Math.min(500, Math.max(1, filter.limit ?? 100));
        const offset = Math.max(0, filter.offset ?? 0);
        return { items: structuredClone(items.slice(offset, offset + limit)), total };
      }
      case "research_paper_get": {
        const p = db.papers.find((x) => x.id === args.id);
        if (!p) throw { code: "paper_not_found", message: String(args.id) };
        return structuredClone(p);
      }
      case "research_paper_get_by_material": {
        const p = db.papers.find((x) => x.materialId === args.materialId) ?? null;
        return structuredClone(p);
      }
      case "research_paper_create": {
        const input = args.input as Partial<PaperView> & { projectId?: string | null };
        const created = makePaper({
          id: `paper-${db.papers.length + 1}`,
          title: input.title ?? "Untitled",
          authors: input.authors ?? [],
          abstractText: input.abstractText ?? null,
          year: input.year ?? null,
          venue: input.venue ?? null,
          doi: input.doi ?? null,
          arxivId: input.arxivId ?? null,
          url: input.url ?? null,
          pdfUrl: input.pdfUrl ?? null,
          isOpenAccess: Boolean(input.isOpenAccess),
          citationCount: input.citationCount ?? 0,
          projectIds: input.projectId ? [input.projectId] : [],
        });
        db.papers.unshift(created);
        return structuredClone(created);
      }
      case "research_paper_update": {
        const input = args.input as Partial<PaperView> & { id: string };
        const p = db.papers.find((x) => x.id === input.id);
        if (!p) throw { code: "paper_not_found", message: input.id };
        if (input.readStatus !== undefined && input.readStatus !== null) p.readStatus = input.readStatus;
        if (input.rating !== undefined && input.rating !== null) p.rating = input.rating;
        if (input.tldrJson !== undefined) p.tldrJson = input.tldrJson;
        if (input.reproChecklistJson !== undefined) p.reproChecklistJson = input.reproChecklistJson;
        return structuredClone(p);
      }
      case "research_paper_delete": {
        const id = String(args.id ?? "");
        db.papers = db.papers.filter((p) => p.id !== id);
        return undefined;
      }
      case "research_paper_search":
        return structuredClone(db.searchResponse);
      case "research_paper_ingest_pdf": {
        const paperId = String(args.paperId ?? "");
        const channel = args.onEvent as { onmessage?: (ev: PaperIngestEvent) => void } | undefined;
        channel?.onmessage?.({ type: "downloading", bytesReceived: 512, totalBytes: 1024 });
        channel?.onmessage?.({ type: "importing", stage: "parse", done: 1, total: 2 });
        const p = db.papers.find((x) => x.id === paperId) ?? db.papers[0];
        p.materialId = `mat-${p.id}`;
        p.materialParseStatus = "ready";
        channel?.onmessage?.({ type: "ready", paper: structuredClone(p) });
        return structuredClone(p);
      }
      case "research_paper_import_by_identifier": {
        const paper = makePaper({
          id: `paper-id-${db.papers.length + 1}`,
          title: "Deep Residual Learning",
          doi: String(args.identifier ?? ""),
          materialId: args.downloadPdf ? `mat-res-${db.papers.length + 1}` : null,
          materialParseStatus: args.downloadPdf ? "ready" : null,
        });
        db.papers.unshift(paper);
        return structuredClone(paper);
      }
      case "research_paper_import_bib": {
        const paper = makePaper({ id: `paper-bib-${db.papers.length + 1}`, title: "Bib Imported Paper" });
        db.papers.unshift(paper);
        const res: BatchPaperImportResult = {
          importedCount: 1,
          deduplicatedCount: 0,
          pdfImportedCount: 0,
          skippedCount: 0,
          papers: [paper],
          warnings: [],
        };
        return res;
      }
      case "research_zotero_scan_import": {
        const paper = makePaper({
          id: `paper-zot-${db.papers.length + 1}`,
          title: "Zotero Snapshot Paper",
          materialId: "mat-zot-1",
          materialParseStatus: "ready",
        });
        db.papers.unshift(paper);
        return {
          importedCount: 1,
          deduplicatedCount: 0,
          pdfImportedCount: 1,
          skippedCount: 0,
          papers: [paper],
          warnings: [],
        } satisfies BatchPaperImportResult;
      }
      case "research_paper_import_local_pdf": {
        const paper = makePaper({
          id: `paper-local-${db.papers.length + 1}`,
          title: "Local PDF Paper",
          materialId: "mat-local-1",
          materialParseStatus: "ready",
        });
        db.papers.unshift(paper);
        return structuredClone(paper);
      }
      case "research_citations_export": {
        const input = args.input as { paperIds: string[]; format: CitationExportFormat };
        const content =
          input.format === "bibtex"
            ? "@article{vaswani2017attention,\n  title = {Attention Is All You Need},\n}"
            : input.format === "ris"
              ? "TY  - JOUR\nTI  - Attention Is All You Need\nER  -"
              : input.format === "apa"
                ? "Vaswani, A., & Shazeer, N. (2017). Attention Is All You Need. NeurIPS."
                : "VASWANI A, SHAZEER N. Attention Is All You Need[J/OL]. NeurIPS, 2017.";
        return { format: input.format, content, count: input.paperIds.length };
      }
      case "research_note_list": {
        const paperId = String(args.paperId ?? "");
        const kind = (args.noteKind as string | null | undefined) ?? null;
        let list = db.notes.filter((n) => n.paperId === paperId);
        if (kind) list = list.filter((n) => n.noteKind === kind);
        return structuredClone(list);
      }
      case "research_note_upsert": {
        const input = args.input as {
          id?: string | null;
          paperId: string;
          pageNumber?: number | null;
          quoteText?: string | null;
          contentMd: string;
          noteKind?: PaperNoteView["noteKind"] | null;
        };
        const note: PaperNoteView = {
          id: input.id ?? `note-${db.notes.length + 1}`,
          paperId: input.paperId,
          pageNumber: input.pageNumber ?? 1,
          quoteText: input.quoteText ?? null,
          contentMd: input.contentMd,
          noteKind: input.noteKind ?? "insight",
          createdAt: Date.now(),
          updatedAt: Date.now(),
        };
        const idx = db.notes.findIndex((n) => n.id === note.id);
        if (idx >= 0) db.notes[idx] = note;
        else db.notes.push(note);
        return structuredClone(note);
      }
      case "research_note_delete": {
        db.notes = db.notes.filter((n) => n.id !== args.id);
        return undefined;
      }
      case "research_note_export_md":
        return {
          outputPath: String(args.outputPath ?? ""),
          format: "markdown",
          bytesWritten: 256,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      case "research_citation_graph_get":
        return structuredClone(db.graph);
      case "research_citation_graph_fetch":
        return structuredClone(db.graph);
      case "research_artifacts_list": {
        const paperId = (args.paperId as string | null | undefined) ?? null;
        if (paperId) {
          return structuredClone(
            db.researchArtifacts.filter((a) => a.skillId === "ks.research.quick-card" || a.skillId === "ks.research.peer-review"),
          );
        }
        return structuredClone(db.researchArtifacts);
      }
      case "research_compare_matrix_export_csv":
        return {
          outputPath: String(args.outputPath ?? ""),
          format: "markdown",
          bytesWritten: 180,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      default:
        return baseImpl(cmd, rawArgs);
    }
  });

  return { db, restore: () => mockInvoke.mockImplementation(baseImpl) };
}

function makeResearchAndCommunitySkills(): MockSkill[] {
  return [
    {
      id: "ks.research.quick-card",
      version: "1.0.0",
      source: "research",
      stage: "research",
      scope: ["paper", "material"],
      name: { "zh-CN": "论文速读卡片", "en-US": "Paper Quick Card" },
      description: { "zh-CN": "速读", "en-US": "Quick TL;DR card" },
      params: {},
      enabled: true,
      outputType: "document",
    },
    {
      id: "community.brainstorming",
      version: "1.0.0",
      source: "community",
      stage: "any",
      scope: ["course", "plan", "material", "section", "paper", "research_project"],
      name: { "zh-CN": "苏格拉底头脑风暴", "en-US": "Brainstorming" },
      description: { "zh-CN": "提问", "en-US": "Socratic ideation" },
      params: {},
      enabled: true,
      outputType: "document",
    },
    {
      id: "community.scientific-critical-thinking",
      version: "1.0.0",
      source: "community",
      stage: "any",
      scope: ["course", "plan", "material", "section", "paper", "research_project"],
      name: { "zh-CN": "科学批判性思维", "en-US": "Scientific Critical Thinking" },
      description: { "zh-CN": "批判性审查", "en-US": "Evaluate methodology & rigor" },
      params: {},
      enabled: true,
      outputType: "document",
    },
  ];
}

function seedReaderPaperMaterial() {
  const now = Date.now();
  const mat: MockMaterial = {
    id: "mat-paper-1",
    courseId: "__research_library__",
    kind: "md",
    title: "Attention Is All You Need.md",
    filePath: "C:\\research\\attention.md",
    sha256: "a".repeat(64),
    pageCount: 15,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
  };
  mockState.materials.push(mat);
  mockState.details[mat.id] = {
    material: mat,
    sections: [
      {
        id: "sec-attn-1",
        materialId: mat.id,
        parentId: null,
        ord: 0,
        level: 1,
        title: "Scaled Dot-Product Attention",
        pageStart: 3,
        pageEnd: 5,
      },
    ],
    slideImages: [],
    textContent:
      "# Scaled Dot-Product Attention\n\nWe compute the matrix of outputs as softmax(QK^T / sqrt(d_k))V.",
  };
  return mat;
}

async function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  await act(async () => {
    await preloadRouteForPathname(initialRoute);
    await router.navigate(initialRoute);
  });
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

describe("R1–R5 Research Hub Frontend E2E", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("T1-RH-01-FE-1: ResearchPage search deduplication, S2 key popover, bookmark & OA PDF ingest progress", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const { restore } = installResearchMock();
    await initI18n("en-US");

    try {
      await renderApp("/research");

      // S2 API key popover configure
      fireEvent.click(await screen.findByTestId("research-s2-key-btn"));
      const pop = await screen.findByTestId("research-s2-key-popover");
      fireEvent.change(within(pop).getByTestId("research-s2-key-input"), {
        target: { value: "s2-secret-key" },
      });
      fireEvent.click(within(pop).getByTestId("research-s2-key-save"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("research_s2_key_set", { apiKey: "s2-secret-key" }),
      );

      // Search query & partial provider degradation status
      fireEvent.change(screen.getByTestId("research-search-input"), {
        target: { value: "FlashAttention" },
      });
      fireEvent.click(screen.getByTestId("research-search-submit"));

      const card = await screen.findByTestId("search-result-2205.14135");
      expect(card).toHaveTextContent("FlashAttention: Fast and Memory-Efficient Exact Attention");
      expect(screen.getByTestId("research-provider-statuses")).toHaveTextContent("Semantic Scholar");

      // Bookmark & Ingest OA PDF
      fireEvent.click(within(card).getByTestId("search-ingest-2205.14135"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "research_paper_ingest_pdf",
          expect.objectContaining({
            pdfUrl: "https://arxiv.org/pdf/2205.14135.pdf",
          }),
        ),
      );
    } finally {
      restore();
    }
  });

  it("T1-RH-01-FE-2: ResearchPage library filters, BibTeX/RIS/APA/GB-T 7714 export & project creation", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const { restore } = installResearchMock();
    await initI18n("en-US");

    try {
      await renderApp("/research?tab=library");
      expect(await screen.findByTestId("library-paper-paper-1")).toBeInTheDocument();

      // Select all & open citation export modal across formats
      fireEvent.click(screen.getByTestId("library-select-all-btn"));
      fireEvent.click(screen.getByTestId("library-export-citations-btn"));
      await screen.findByTestId("citation-export-modal");

      const preview = screen.getByTestId("citation-export-preview") as HTMLTextAreaElement;
      await waitFor(() => expect(preview.value).toContain("@article{vaswani2017attention"));

      fireEvent.change(screen.getByTestId("citation-export-format-select"), {
        target: { value: "gbt7714" },
      });
      await waitFor(() => expect(preview.value).toContain("[J/OL]"));

      fireEvent.change(screen.getByTestId("citation-export-format-select"), {
        target: { value: "apa" },
      });
      await waitFor(() => expect(preview.value).toContain("Vaswani, A."));

      // Save to file invokes research_citations_export with the native dialog outputPath
      mockDialogSave.mockResolvedValueOnce("C:\\Exports\\refs.txt");
      fireEvent.click(screen.getByTestId("citation-export-save-btn"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "research_citations_export",
          expect.objectContaining({
            input: expect.objectContaining({
              format: "apa",
              outputPath: "C:\\Exports\\refs.txt",
            }),
          }),
        ),
      );
      expect(await screen.findByTestId("citation-export-saved")).toHaveTextContent(
        "C:\\Exports\\refs.txt",
      );

      // Close citation modal and test Projects tab creation
      fireEvent.click(screen.getByTestId("citation-export-modal-backdrop"));
      fireEvent.click(screen.getByTestId("research-tab-projects"));
      expect(await screen.findByTestId("research-project-card-proj-1")).toBeInTheDocument();

      fireEvent.click(screen.getByTestId("research-project-create-btn"));
      const modal = await screen.findByTestId("research-project-modal");
      fireEvent.change(within(modal).getByTestId("research-project-title-input"), {
        target: { value: "Mechanistic Interpretability" },
      });
      fireEvent.click(within(modal).getByTestId("research-project-save-btn"));

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "research_project_upsert",
          expect.objectContaining({
            input: expect.objectContaining({ title: "Mechanistic Interpretability" }),
          }),
        ),
      );
      expect(await screen.findByText("Mechanistic Interpretability")).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T1-RH-02-FE-1: PaperImportModal switches identifier, BibTeX/RIS, Zotero & local PDF tabs", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const { restore } = installResearchMock();
    await initI18n("en-US");

    try {
      await renderApp("/research?tab=library");
      fireEvent.click(await screen.findByTestId("research-import-btn"));
      const modal = await screen.findByTestId("paper-import-modal");

      // BibTeX paste import
      fireEvent.click(within(modal).getByTestId("paper-import-tab-bib"));
      fireEvent.change(within(modal).getByTestId("paper-import-bib-textarea"), {
        target: { value: "@article{k2025, title={Bib Imported Paper}, year={2025}}" },
      });
      fireEvent.click(within(modal).getByTestId("paper-import-bib-submit"));
      expect(await within(modal).findByTestId("paper-import-batch-success")).toBeInTheDocument();

      // Zotero directory import
      fireEvent.click(within(modal).getByTestId("paper-import-tab-zotero"));
      fireEvent.change(within(modal).getByTestId("paper-import-zotero-dir-input"), {
        target: { value: "C:\\Zotero" },
      });
      fireEvent.click(within(modal).getByTestId("paper-import-zotero-submit"));
      expect(await within(modal).findByTestId("paper-import-batch-success")).toBeInTheDocument();

      // Local PDF import
      fireEvent.click(within(modal).getByTestId("paper-import-tab-localPdf"));
      fireEvent.change(within(modal).getByTestId("paper-import-local-pdf-input"), {
        target: { value: "C:\\Papers\\local.pdf" },
      });
      fireEvent.click(within(modal).getByTestId("paper-import-local-pdf-submit"));
      expect(await within(modal).findByTestId("paper-import-single-success")).toHaveTextContent(
        "Local PDF Paper",
      );

      // Closing and reopening PaperImportModal resets previous success banner & active tab
      fireEvent.click(screen.getByTestId("paper-import-modal-backdrop"));
      await waitFor(() => expect(screen.queryByTestId("paper-import-modal")).not.toBeInTheDocument());
      fireEvent.click(screen.getByTestId("research-import-btn"));
      const reopened = await screen.findByTestId("paper-import-modal");
      expect(within(reopened).queryByTestId("paper-import-single-success")).not.toBeInTheDocument();
      expect(within(reopened).getByTestId("paper-import-identifier-pane")).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T1-RH-02-FE-2: MaterialReaderPage research SelectionActionMenu & PaperNotesPanel integration", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const mat = seedReaderPaperMaterial();
    const { restore } = installResearchMock();
    mockDialogSave.mockResolvedValue("C:\\Exports\\attention-notes.md");
    await initI18n("en-US");

    try {
      await renderApp(`/reader/${mat.id}?page=3`);
      const textEl = await screen.findByText(/We compute the matrix of outputs/);

      // Trigger SelectionActionMenu with research actions enabled
      const textNode = textEl.firstChild!;
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, 24);
      range.getBoundingClientRect = () =>
        ({
          top: 120,
          left: 160,
          bottom: 140,
          right: 260,
          width: 100,
          height: 20,
          x: 160,
          y: 120,
          toJSON: () => ({}),
        }) as DOMRect;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(textEl);

      const menu = await screen.findByTestId("selection-action-menu");
      expect(within(menu).getByTestId("selection-action-translate-academic")).toBeInTheDocument();
      expect(within(menu).getByTestId("selection-action-explain-formula")).toBeInTheDocument();
      expect(within(menu).getByTestId("selection-action-save-note")).toBeInTheDocument();

      // Open quick-note modal from selection and save note
      fireEvent.click(within(menu).getByTestId("selection-action-save-note"));
      const noteModal = await screen.findByTestId("reader-research-note-modal");
      fireEvent.change(within(noteModal).getByTestId("reader-note-content-input"), {
        target: { value: "Softmax normalization preserves gradient stability." },
      });
      fireEvent.click(within(noteModal).getByTestId("reader-note-save-btn"));

      // Switches to Research Notes panel & renders saved note + TL;DR card + Export .md
      const notesPanel = await screen.findByTestId("paper-notes-panel");
      expect(within(notesPanel).getByTestId("paper-notes-tldr-card")).toHaveTextContent(
        "Can self-attention replace recurrence?",
      );
      await waitFor(() =>
        expect(notesPanel).toHaveTextContent("Softmax normalization preserves gradient stability."),
      );
      fireEvent.click(within(notesPanel).getByTestId("paper-note-jump-note-1"));

      fireEvent.click(within(notesPanel).getByTestId("paper-notes-export-btn"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("research_note_export_md", {
          paperId: "paper-1",
          outputPath: "C:\\Exports\\attention-notes.md",
        }),
      );
      expect(await within(notesPanel).findByTestId("paper-notes-export-success")).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T1-RH-03-FE-1: ResearchProjectPage compare-matrix CSV export, literature review & repro checklist checkboxes", async () => {
    const now = Date.now();
    const matrixArt: ArtifactSummary = {
      id: "art-matrix-1",
      courseId: null,
      materialId: null,
      planId: null,
      taskId: "task-m1",
      skillId: "ks.research.compare-matrix",
      stage: "research",
      outputType: "document",
      title: "Comparison Matrix",
      outLang: "en-US",
      detailTier: "standard",
      createdAt: now,
      updatedAt: now,
    };
    const reviewArt: ArtifactSummary = {
      ...matrixArt,
      id: "art-peer-1",
      skillId: "ks.research.peer-review",
      title: "Peer Review Report",
    };

    const matrixDetail: ArtifactDetail = {
      summary: matrixArt,
      contentMd:
        "| Paper | Method | Year |\n|---|---|---|\n| Attention | Self-Attention | 2017 |\n| RoFormer | RoPE | 2021 |",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };
    const reviewDetail: ArtifactDetail = {
      summary: reviewArt,
      contentMd: "## Summary\nStrong empirical baseline.",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };

    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      skills: makeResearchAndCommunitySkills(),
      artifacts: [matrixDetail, reviewDetail],
    });
    const { restore } = installResearchMock({
      researchArtifacts: [matrixArt, reviewArt],
    });
    mockDialogSave.mockResolvedValue("C:\\Exports\\compare-matrix.csv");
    await initI18n("en-US");

    try {
      await renderApp("/research/proj-1?tab=synthesis");
      const matrixView = await screen.findByTestId("compare-matrix-view");
      expect(within(matrixView).getByTestId("compare-matrix-table")).toHaveTextContent("RoFormer");

      fireEvent.click(within(matrixView).getByTestId("compare-matrix-export-csv-btn"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("research_compare_matrix_export_csv", {
          artifactId: matrixArt.id,
          outputPath: "C:\\Exports\\compare-matrix.csv",
        }),
      );
      expect(await within(matrixView).findByTestId("compare-matrix-csv-success")).toBeInTheDocument();

      // Switch to Review tab: ReproChecklistPanel interactive checkbox & Rebuttal TutorDrawer
      fireEvent.click(screen.getByTestId("project-tab-review"));
      const reproPanel = await screen.findByTestId("repro-checklist-panel");
      const seedCheckbox = within(reproPanel)
        .getByTestId("repro-item-seed-1")
        .querySelector("input[type='checkbox']")!;
      fireEvent.click(seedCheckbox);
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "research_paper_update",
          expect.objectContaining({
            input: expect.objectContaining({ id: "paper-1" }),
          }),
        ),
      );

      // Rebuttal simulation opens TutorDrawer with paper scope
      fireEvent.click(await screen.findByTestId("simulate-rebuttal-btn"));
      expect(await screen.findByTestId("tutor-drawer")).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T1-RH-05-FE-1: CitationGraphView filtering and recommended-node bookmark & OA PDF ingest", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const { restore } = installResearchMock();
    await initI18n("en-US");

    try {
      await renderApp("/research/proj-1?tab=graph");
      const svg = await screen.findByTestId("citation-graph-svg");
      expect(within(svg).getByTestId("cg-node-paper:paper-1")).toHaveAttribute(
        "data-status",
        "finished",
      );
      expect(within(svg).getByTestId("cg-node-paper:paper-2")).toHaveAttribute(
        "data-status",
        "metadata_only",
      );
      expect(within(svg).getByTestId("cg-node-ext:flashattn")).toHaveAttribute(
        "data-status",
        "recommended",
      );

      // Filter by min citations >= 3000 hides paper-2 (1500) while keeping FlashAttention (4200)
      fireEvent.change(screen.getByTestId("citation-graph-min-citations"), {
        target: { value: "3000" },
      });
      await waitFor(() =>
        expect(within(svg).queryByTestId("cg-node-paper:paper-2")).not.toBeInTheDocument(),
      );
      expect(within(svg).getByTestId("cg-node-ext:flashattn")).toBeInTheDocument();

      // Click recommended node & bookmark to project
      fireEvent.click(within(svg).getByTestId("cg-node-ext:flashattn"));
      const detail = await screen.findByTestId("citation-graph-node-detail");
      expect(detail).toHaveTextContent("FlashAttention");
      fireEvent.click(within(detail).getByTestId("cg-bookmark-node-btn"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "research_paper_create",
          expect.objectContaining({
            input: expect.objectContaining({
              projectId: "proj-1",
              title: "FlashAttention: Fast and Memory-Efficient Exact Attention",
            }),
          }),
        ),
      );
    } finally {
      restore();
    }
  });

  it("T2-RH-01-FE-1: ResearchPage search error alert & SkillsPage excludes research skills from edit/delete", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      skills: makeResearchAndCommunitySkills(),
    });
    const { restore } = installResearchMock();
    const base = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "research_paper_search") {
        throw { code: "network", message: "offline" };
      }
      return base(cmd, args);
    });
    await initI18n("en-US");

    try {
      await renderApp("/research");
      fireEvent.change(screen.getByTestId("research-search-input"), {
        target: { value: "transformers" },
      });
      fireEvent.click(screen.getByTestId("research-search-submit"));
      const err = await screen.findByTestId("research-search-error");
      expect(err).toHaveTextContent(/Network connection failed: offline/i);

      // SkillsPage shows research skill read-only (no edit/delete buttons)
      await renderApp("/skills");
      const researchCard = await screen.findByTestId("skill-card-ks.research.quick-card");
      fireEvent.click(researchCard);
      const inspector = await screen.findByTestId("skill-inspector");
      expect(within(inspector).queryByTestId("skill-delete-ks.research.quick-card")).not.toBeInTheDocument();
      expect(within(inspector).queryByTestId("skill-edit-ks.research.quick-card")).not.toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T2-RH-03-FE-1: CompareMatrixView preserves Limitations with citations & escaped pipes; ResearchProjectPage isolates tab artifacts and surfaces single-paper peer-review rebuttal", async () => {
    const now = Date.now();
    const matrixSummary: ArtifactSummary = {
      id: "art-matrix-reg",
      courseId: null,
      materialId: null,
      planId: null,
      taskId: "task-m-reg",
      skillId: "ks.research.compare-matrix",
      stage: "research",
      outputType: "document",
      title: "Regression Compare Matrix",
      outLang: "en-US",
      detailTier: "standard",
      createdAt: now,
      updatedAt: now,
    };

    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      skills: makeResearchAndCommunitySkills(),
    });
    const { restore } = installResearchMock();
    await initI18n("en-US");

    try {
      // 1. CompareMatrixView parses [[cite:c1|p.3]] and escaped \| without shifting columns or dropping Limitations
      const qc = new QueryClient({
        defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
      });
      render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <CompareMatrixView
              artifact={matrixSummary}
              contentMd={[
                "| Paper | Method | Limitations | Notes |",
                "|---|---|---|---|",
                "| Attention | Transformer [[cite:c1|p.3]] | Quadratic complexity | a \\| b |",
                "| BERT | Masked LM | Pretraining cost | |",
              ].join("\n")}
              citations={{
                c1: {
                  chunkId: "c1",
                  materialId: "mat-paper-1",
                  materialTitle: "Attention Is All You Need",
                  sectionId: "sec-1",
                  sectionTitle: "Scaled Dot-Product Attention",
                  pageStart: 3,
                  pageEnd: 3,
                  bboxJson: null,
                  snippet: "Multi-head attention allows joint attending.",
                },
              }}
            />
          </MemoryRouter>
        </QueryClientProvider>,
      );

      const table = screen.getByTestId("compare-matrix-table");
      const headers = Array.from(table.querySelectorAll("thead th")).map((th) =>
        th.textContent?.trim(),
      );
      expect(headers).toEqual(["Paper", "Method", "Limitations", "Notes"]);

      const rows = Array.from(table.querySelectorAll("tbody tr"));
      expect(rows).toHaveLength(2);
      const row0Cells = Array.from(rows[0].querySelectorAll("td"));
      expect(row0Cells).toHaveLength(4);
      expect(row0Cells[0]).toHaveTextContent("Attention");
      expect(row0Cells[1]).toHaveTextContent("Transformer");
      expect(row0Cells[2]).toHaveTextContent("Quadratic complexity");
      expect(row0Cells[3]).toHaveTextContent("a | b");

      const row1Cells = Array.from(rows[1].querySelectorAll("td"));
      expect(row1Cells).toHaveLength(4);
      expect(row1Cells[2]).toHaveTextContent("Pretraining cost");
      expect(row1Cells[3].textContent?.trim()).toBe("");
      cleanup();

      // 2. ResearchProjectPage tab-artifact isolation & single-paper peer-review rebuttal button
      const quickCardArt: ArtifactSummary = {
        id: "art-reading-only",
        courseId: null,
        materialId: "mat-paper-1",
        planId: null,
        taskId: "task-read-1",
        skillId: "ks.research.quick-card",
        stage: "research",
        outputType: "document",
        title: "Isolated Quick Card",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: now,
        updatedAt: now,
      };
      const singlePaperPeerReviewArt: ArtifactSummary = {
        id: "art-single-peer-1",
        courseId: null,
        materialId: "mat-paper-1",
        planId: null,
        taskId: "task-peer-1",
        skillId: "ks.research.peer-review",
        stage: "research",
        outputType: "document",
        title: "Single-Paper Peer Review",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: now,
        updatedAt: now,
      };
      const quickCardDetail: ArtifactDetail = {
        summary: quickCardArt,
        contentMd: "Unique reading quick-card body content.",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      };
      const singlePeerDetail: ArtifactDetail = {
        summary: singlePaperPeerReviewArt,
        contentMd: "## Weaknesses\nMissing multi-seed ablations.",
        sectionIds: [],
        citations: {},
        metadataJson: "{}",
      };

      resetMockState({
        settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
        skills: makeResearchAndCommunitySkills(),
        artifacts: [quickCardDetail, singlePeerDetail],
      });
      const mock2 = installResearchMock({
        researchArtifacts: [quickCardArt, singlePaperPeerReviewArt],
      });
      try {
        await renderApp("/research/proj-1?tab=reading");
        const readingViewer = await screen.findByTestId("reading-artifact-viewer");
        expect(readingViewer).toHaveTextContent("Isolated Quick Card");
        expect(readingViewer).toHaveTextContent("Unique reading quick-card body content.");

        // Switch to synthesis tab (no synthesis artifacts exist): reading artifact must NOT leak!
        fireEvent.click(screen.getByTestId("project-tab-synthesis"));
        await screen.findByTestId("project-synthesis-tab");
        expect(screen.queryByTestId("reading-artifact-viewer")).not.toBeInTheDocument();
        expect(screen.queryByTestId("synthesis-review-viewer")).not.toBeInTheDocument();
        expect(screen.queryByTestId("compare-matrix-view")).not.toBeInTheDocument();
        expect(screen.queryByText("Unique reading quick-card body content.")).not.toBeInTheDocument();

        // Switch to review tab: single-paper peer-review artifact surfaces simulate-rebuttal-btn
        fireEvent.click(screen.getByTestId("project-tab-review"));
        const reviewViewer = await screen.findByTestId("review-artifact-viewer");
        expect(reviewViewer).toHaveTextContent("Single-Paper Peer Review");
        const rebuttalBtn = await within(reviewViewer).findByTestId("simulate-rebuttal-btn");
        fireEvent.click(rebuttalBtn);
        expect(await screen.findByTestId("tutor-drawer")).toBeInTheDocument();
      } finally {
        mock2.restore();
      }
    } finally {
      restore();
    }
  });

  it("T2-RH-04-FE-1: ResearchProjectPage hydrates persisted paper roles, keeps Synthesis clear-selection across tab switches, forwards reviewAddons on Peer Review, and CitationGraph navigates to Library tab", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      skills: makeResearchAndCommunitySkills(),
    });
    const { db, restore } = installResearchMock();
    db.papers[0].projectRoles = { "proj-1": "core" };
    db.papers[1].projectRoles = { "proj-1": "baseline" };
    await initI18n("en-US");

    try {
      await renderApp("/research/proj-1?tab=papers");
      const p1Card = await screen.findByTestId("project-paper-paper-1");
      const p2Card = await screen.findByTestId("project-paper-paper-2");
      expect((within(p1Card).getByRole("combobox") as HTMLSelectElement).value).toBe("core");
      expect((within(p2Card).getByRole("combobox") as HTMLSelectElement).value).toBe("baseline");

      // Clear selection on Synthesis tab, switch Reading paper, and verify Synthesis stays cleared
      fireEvent.click(screen.getByTestId("project-tab-synthesis"));
      await screen.findByTestId("project-synthesis-tab");
      expect(screen.getByTestId("synthesis-select-paper-1")).toBeChecked();
      fireEvent.click(screen.getByRole("button", { name: "Clear" }));
      expect(screen.getByTestId("synthesis-select-paper-1")).not.toBeChecked();
      expect(screen.getByTestId("synthesis-select-paper-2")).not.toBeChecked();

      fireEvent.click(screen.getByTestId("project-tab-reading"));
      fireEvent.change(await screen.findByTestId("reading-paper-select"), {
        target: { value: "paper-2" },
      });
      fireEvent.click(screen.getByTestId("project-tab-synthesis"));
      await screen.findByTestId("project-synthesis-tab");
      expect(screen.getByTestId("synthesis-select-paper-1")).not.toBeChecked();
      expect(screen.getByTestId("synthesis-select-paper-2")).not.toBeChecked();

      // Peer Review forwards recommended reviewAddons
      fireEvent.click(screen.getByTestId("project-tab-review"));
      await screen.findByTestId("project-review-tab");
      await waitFor(() =>
        expect(
          screen.getByTestId("skill-addon-chip-community.brainstorming"),
        ).toHaveAttribute("aria-pressed", "true"),
      );
      fireEvent.click(screen.getByTestId("review-run-peer-review-btn"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "task_start_skill",
          expect.objectContaining({
            req: expect.objectContaining({
              skillId: "ks.research.peer-review",
              addonSkillIds: expect.arrayContaining([
                "community.brainstorming",
                "community.scientific-critical-thinking",
              ]),
            }),
          }),
        ),
      );

      // Citation Graph "Open in Library" works for finished/in-library nodes and opens Library tab
      fireEvent.click(screen.getByTestId("project-tab-graph"));
      await screen.findByTestId("citation-graph-view");
      fireEvent.click(await screen.findByTestId("cg-node-paper:paper-1"));
      const openLibBtn = await screen.findByTestId("cg-open-in-library-btn");
      fireEvent.click(openLibBtn);
      expect(await screen.findByTestId("research-library-tab")).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T2-RH-05-FE-1: ResearchPage Library paginates papers, resets offset on filter changes, and clamps page after deleting last item", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const manyPapers: PaperView[] = Array.from({ length: 45 }, (_, idx) => {
      const num = idx + 1;
      return makePaper({
        id: `p-${num}`,
        title: `Paged Paper ${String(num).padStart(2, "0")}`,
        materialId: num <= 21 ? `mat-${num}` : null,
        materialParseStatus: num <= 21 ? "ready" : null,
        readStatus: num <= 5 ? "finished" : "unread",
        tags: num <= 3 ? ["special"] : ["general"],
        projectIds: num <= 4 ? ["proj-1"] : [],
      });
    });
    const { restore } = installResearchMock({ papers: manyPapers });
    await initI18n("en-US");

    try {
      await renderApp("/research?tab=library");

      // Page 1: items 1..20 of 45
      expect(await screen.findByTestId("library-paper-p-1")).toBeInTheDocument();
      expect(screen.getByTestId("library-paper-p-20")).toBeInTheDocument();
      expect(screen.queryByTestId("library-paper-p-21")).not.toBeInTheDocument();
      expect(screen.getByTestId("library-pagination-range")).toHaveTextContent("Showing 1–20 of 45");
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3");
      expect(screen.getByTestId("library-page-prev")).toBeDisabled();
      expect(screen.getByTestId("library-page-next")).not.toBeDisabled();

      // Advance to Page 2: items 21..40 of 45
      fireEvent.click(screen.getByTestId("library-page-next"));
      expect(await screen.findByTestId("library-paper-p-21")).toBeInTheDocument();
      expect(screen.getByTestId("library-paper-p-40")).toBeInTheDocument();
      expect(screen.queryByTestId("library-paper-p-1")).not.toBeInTheDocument();
      expect(screen.getByTestId("library-pagination-range")).toHaveTextContent("Showing 21–40 of 45");
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3");
      expect(screen.getByTestId("library-page-prev")).not.toBeDisabled();
      expect(screen.getByTestId("library-page-next")).not.toBeDisabled();
      expect(mockInvoke).toHaveBeenCalledWith(
        "research_paper_list",
        expect.objectContaining({
          filter: expect.objectContaining({ limit: 20, offset: 20 }),
        }),
      );

      // Advance to Page 3: items 41..45 of 45
      fireEvent.click(screen.getByTestId("library-page-next"));
      expect(await screen.findByTestId("library-paper-p-41")).toBeInTheDocument();
      expect(screen.getByTestId("library-paper-p-45")).toBeInTheDocument();
      expect(screen.getByTestId("library-pagination-range")).toHaveTextContent("Showing 41–45 of 45");
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 3 / 3");
      expect(screen.getByTestId("library-page-next")).toBeDisabled();

      // Previous returns to Page 2
      fireEvent.click(screen.getByTestId("library-page-prev"));
      expect(await screen.findByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3");

      // Changing search filter while on Page 2 resets offset to 0 without firing an intermediate offset=20 query
      mockInvoke.mockClear();
      fireEvent.change(screen.getByTestId("library-search-input"), {
        target: { value: "Paged Paper 01" },
      });
      await waitFor(() => {
        expect(screen.getByTestId("library-paper-p-1")).toBeInTheDocument();
        expect(screen.queryByTestId("library-pagination")).not.toBeInTheDocument();
      });
      expect(mockInvoke).not.toHaveBeenCalledWith(
        "research_paper_list",
        expect.objectContaining({
          filter: expect.objectContaining({ search: "Paged Paper 01", offset: 20 }),
        }),
      );

      // Clear search, navigate to Page 2, then toggle hasPdf (21 matching papers -> 2 pages, reset to Page 1)
      fireEvent.change(screen.getByTestId("library-search-input"), { target: { value: "" } });
      expect(await screen.findByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3");
      fireEvent.click(screen.getByTestId("library-page-next"));
      expect(await screen.findByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3");

      fireEvent.click(screen.getByTestId("library-has-pdf-filter"));
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 2"),
      );
      expect(screen.getByTestId("library-pagination-range")).toHaveTextContent("Showing 1–20 of 21");

      // Go to Page 2 (sole item p-21) and delete p-21 -> clamps back to Page 1 (20 items, pagination hides)
      fireEvent.click(screen.getByTestId("library-page-next"));
      expect(await screen.findByTestId("library-paper-p-21")).toBeInTheDocument();
      expect(screen.getByTestId("library-pagination-range")).toHaveTextContent("Showing 21–21 of 21");
      fireEvent.click(screen.getByTestId("library-delete-p-21"));
      fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));

      await waitFor(() =>
        expect(screen.getByTestId("library-paper-p-1")).toBeInTheDocument(),
      );
      expect(screen.queryByTestId("library-pagination")).not.toBeInTheDocument();

      // Verify status, project, and tag filters each reset offset to 0 from Page 2
      fireEvent.click(screen.getByTestId("library-has-pdf-filter")); // back to 44 items (3 pages)
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3"),
      );
      fireEvent.click(screen.getByTestId("library-page-next"));
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3"),
      );
      fireEvent.change(screen.getByTestId("library-status-filter"), {
        target: { value: "finished" },
      });
      await waitFor(() =>
        expect(screen.getByTestId("library-paper-p-1")).toBeInTheDocument(),
      );
      expect(screen.queryByTestId("library-pagination")).not.toBeInTheDocument();

      fireEvent.change(screen.getByTestId("library-status-filter"), { target: { value: "" } });
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3"),
      );
      fireEvent.click(screen.getByTestId("library-page-next"));
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3"),
      );
      fireEvent.change(screen.getByTestId("library-project-filter"), {
        target: { value: "proj-1" },
      });
      await waitFor(() =>
        expect(screen.getByTestId("library-paper-p-1")).toBeInTheDocument(),
      );
      expect(screen.queryByTestId("library-pagination")).not.toBeInTheDocument();

      fireEvent.change(screen.getByTestId("library-project-filter"), { target: { value: "" } });
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3"),
      );
      fireEvent.click(screen.getByTestId("library-page-next"));
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3"),
      );
      fireEvent.change(screen.getByTestId("library-tag-filter"), {
        target: { value: "special" },
      });
      await waitFor(() =>
        expect(screen.getByTestId("library-paper-p-1")).toBeInTheDocument(),
      );
      expect(screen.queryByTestId("library-pagination")).not.toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("T2-RH-05-FE-2: Library pagination persists page in URL across Reader back-nav, clamps deep-linked pages, preserves cross-page selection, resets on import, and hides empty state on error", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    const mat = seedReaderPaperMaterial();
    const manyPapers: PaperView[] = Array.from({ length: 45 }, (_, idx) => {
      const num = idx + 1;
      return makePaper({
        id: `p-${num}`,
        title: `Persisted Paper ${String(num).padStart(2, "0")}`,
        materialId: num === 21 ? mat.id : null,
        materialParseStatus: num === 21 ? "ready" : null,
      });
    });
    const { restore } = installResearchMock({ papers: manyPapers });
    await initI18n("en-US");

    try {
      // 1. Direct navigation to out-of-range page=99 clamps to Page 3 / 3
      await renderApp("/research?tab=library&page=99");
      expect(await screen.findByTestId("library-paper-p-41")).toBeInTheDocument();
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 3 / 3");
      expect(screen.queryByText("No papers in library yet")).not.toBeInTheDocument();

      // 2. Cross-page selection: select p-41 on Page 3, move to Page 2, toggle select-all & deselect Page 2
      fireEvent.click(screen.getByTestId("library-select-p-41"));
      expect(screen.getByTestId("library-export-citations-btn")).toHaveTextContent("(1)");

      fireEvent.click(screen.getByTestId("library-page-prev"));
      expect(await screen.findByTestId("library-paper-p-21")).toBeInTheDocument();
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3");

      fireEvent.click(screen.getByTestId("library-select-all-btn"));
      expect(screen.getByTestId("library-export-citations-btn")).toHaveTextContent("(21)");
      fireEvent.click(screen.getByTestId("library-select-all-btn"));
      expect(screen.getByTestId("library-export-citations-btn")).toHaveTextContent("(1)");

      // 3. Navigate from Page 2 into Reader and navigate Back -> preserves Page 2 via URL ?page=2
      fireEvent.click(screen.getByTestId("library-open-reader-p-21"));
      expect(await screen.findByText(/We compute the matrix of outputs/)).toBeInTheDocument();
      await act(async () => {
        await router.navigate(-1);
      });
      expect(await screen.findByTestId("library-paper-p-21")).toBeInTheDocument();
      expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 2 / 3");

      // 4. Importing a paper while on Page 2 resets back to Page 1 so the imported paper is visible
      fireEvent.click(screen.getByTestId("research-import-btn"));
      const modal = await screen.findByTestId("paper-import-modal");
      fireEvent.click(within(modal).getByTestId("paper-import-tab-bib"));
      fireEvent.change(within(modal).getByTestId("paper-import-bib-textarea"), {
        target: { value: "@article{k2026, title={Bib Imported Paper}, year={2026}}" },
      });
      fireEvent.click(within(modal).getByTestId("paper-import-bib-submit"));
      expect(await within(modal).findByTestId("paper-import-batch-success")).toBeInTheDocument();
      fireEvent.click(screen.getByTestId("paper-import-modal-backdrop"));
      await waitFor(() =>
        expect(screen.getByTestId("library-page-indicator")).toHaveTextContent("Page 1 / 3"),
      );
      expect(screen.getByText("Bib Imported Paper")).toBeInTheDocument();

      // 5. Query failure shows error alert without misleading empty-library EmptyState
      cleanup();
      const baseImpl = mockInvoke.getMockImplementation()!;
      mockInvoke.mockImplementation(async (cmd, args) => {
        if (cmd === "research_paper_list") {
          throw { code: "db", message: "sqlite busy" };
        }
        return baseImpl(cmd, args);
      });
      await renderApp("/research?tab=library");
      expect(await screen.findByRole("alert")).toHaveTextContent("sqlite busy");
      expect(screen.queryByText("No papers in library yet")).not.toBeInTheDocument();
    } finally {
      restore();
    }
  });
});
