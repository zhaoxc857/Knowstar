import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { PaperSearchInput, PaperSearchResponse, PaperView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { PaperImportModal } from "./PaperImportModal";
import { ResearchPage } from "./ResearchPage";

const SAMPLE_SEARCH_RESPONSE: PaperSearchResponse = {
  results: [
    {
      externalId: "conf/nips/ShahD24",
      sourceProvider: "dblp",
      sources: ["dblp", "arxiv"],
      title: "FlashAttention-3: Fast and Accurate Attention",
      authors: ["Jay Shah", "Tri Dao"],
      abstractText: "Hardware-aware asynchronous attention for Hopper GPUs.",
      year: 2024,
      venue: "NeurIPS",
      doi: "10.48550/arxiv.2407.08608",
      arxivId: "2407.08608",
      openalexId: null,
      s2Id: null,
      url: "https://arxiv.org/abs/2407.08608",
      pdfUrl: "https://arxiv.org/pdf/2407.08608.pdf",
      isOpenAccess: true,
      citationCount: 512,
      referenceCount: 48,
      bibtexRaw: null,
      inLibraryPaperId: null,
    },
    {
      externalId: "38123456",
      sourceProvider: "pubmed",
      sources: ["pubmed"],
      title: "In vivo CRISPR-Cas9 therapeutic editing",
      authors: ["Smith JA", "Doe B"],
      abstractText: null,
      year: 2024,
      venue: "Nature Medicine",
      doi: "10.1038/s41591-024-00001-x",
      arxivId: null,
      openalexId: null,
      s2Id: null,
      url: "https://pubmed.ncbi.nlm.nih.gov/38123456/",
      pdfUrl: "https://europepmc.org/backend/ptpmcrender.fcgi?accid=PMC10987654&blobtype=pdf",
      isOpenAccess: true,
      citationCount: 0,
      referenceCount: 0,
      bibtexRaw: null,
      inLibraryPaperId: null,
    },
    {
      externalId: "PPR789012",
      sourceProvider: "biorxiv",
      sources: ["biorxiv"],
      title: "Single-cell foundation models for spatial transcriptomics",
      authors: ["Alice Chen", "Bob Lee"],
      abstractText: "Foundation model for spatial transcriptomics.",
      year: 2024,
      venue: "bioRxiv",
      doi: "10.1101/2024.01.15.575789",
      arxivId: null,
      openalexId: null,
      s2Id: null,
      url: "https://europepmc.org/article/PPR/PPR789012",
      pdfUrl: "https://www.biorxiv.org/content/10.1101/2024.01.15.575789v1.full.pdf",
      isOpenAccess: true,
      citationCount: 14,
      referenceCount: 0,
      bibtexRaw: null,
      inLibraryPaperId: null,
    },
  ],
  providerStatuses: [
    { provider: "arxiv", ok: true, resultCount: 1, errorCode: null, message: null },
    { provider: "dblp", ok: true, resultCount: 1, errorCode: null, message: null },
    { provider: "openalex", ok: true, resultCount: 0, errorCode: null, message: null },
    { provider: "semantic_scholar", ok: false, resultCount: 0, errorCode: "rate_limited", message: "429" },
    { provider: "crossref", ok: true, resultCount: 0, errorCode: null, message: null },
    { provider: "pubmed", ok: true, resultCount: 1, errorCode: null, message: null },
    { provider: "biorxiv", ok: true, resultCount: 1, errorCode: null, message: null },
  ],
};

const CREATED_PAPER: PaperView = {
  id: "paper_imported_1",
  materialId: null,
  materialParseStatus: null,
  title: "In vivo CRISPR-Cas9 therapeutic editing",
  authors: ["Smith JA", "Doe B"],
  abstractText: null,
  year: 2024,
  venue: "Nature Medicine",
  doi: "10.1038/s41591-024-00001-x",
  arxivId: null,
  openalexId: null,
  s2Id: null,
  url: "https://pubmed.ncbi.nlm.nih.gov/38123456/",
  pdfUrl: "https://europepmc.org/backend/ptpmcrender.fcgi?accid=PMC10987654&blobtype=pdf",
  isOpenAccess: true,
  citationCount: 0,
  referenceCount: 0,
  bibtexRaw: null,
  readStatus: "unread",
  rating: 0,
  tags: [],
  tldrJson: null,
  reproChecklistJson: null,
  sourceProvider: "pubmed",
  projectIds: ["proj_bio"],
  projectRoles: {},
  noteCount: 0,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

describe("Research Academic Providers Selector (P2)", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("en-US");
  });

  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.clearAllMocks();
    await i18n.changeLanguage("en-US");
  });

  it("defaults to CS 5 providers and toggles PubMed & bioRxiv with server-side year filters", async () => {
    const captured: { searchInput: PaperSearchInput | null } = { searchInput: null };

    mockIPC((cmd, args) => {
      if (cmd === "research_s2_key_status") return { hasKey: false };
      if (cmd === "research_project_list") return [];
      if (cmd === "research_paper_list") return { items: [], total: 0 };
      if (cmd === "research_paper_search") {
        captured.searchInput = (args as { input: PaperSearchInput }).input;
        return SAMPLE_SEARCH_RESPONSE;
      }
      return null;
    });

    renderWithProviders(<ResearchPage />, { route: "/research?tab=search", path: "/research" });

    // Default CS 5 providers checked; PubMed & bioRxiv opt-in unchecked
    expect(screen.getByTestId("research-provider-arxiv")).toBeChecked();
    expect(screen.getByTestId("research-provider-dblp")).toBeChecked();
    expect(screen.getByTestId("research-provider-openalex")).toBeChecked();
    expect(screen.getByTestId("research-provider-semantic_scholar")).toBeChecked();
    expect(screen.getByTestId("research-provider-crossref")).toBeChecked();
    expect(screen.getByTestId("research-provider-pubmed")).not.toBeChecked();
    expect(screen.getByTestId("research-provider-biorxiv")).not.toBeChecked();

    // 1-click toggle Bio/Med enables both PubMed & bioRxiv
    fireEvent.click(screen.getByTestId("research-preset-biomed"));
    expect(screen.getByTestId("research-provider-pubmed")).toBeChecked();
    expect(screen.getByTestId("research-provider-biorxiv")).toBeChecked();

    fireEvent.change(screen.getByTestId("research-search-input"), {
      target: { value: "CRISPR attention" },
    });
    fireEvent.change(screen.getByTestId("research-search-year-from"), {
      target: { value: "2022" },
    });
    fireEvent.change(screen.getByTestId("research-search-year-to"), {
      target: { value: "2025" },
    });

    fireEvent.click(screen.getByTestId("research-search-submit"));

    await waitFor(() => {
      expect(screen.getByTestId("research-search-results")).toBeInTheDocument();
    });

    expect(captured.searchInput).not.toBeNull();
    expect(captured.searchInput?.providers).toEqual([
      "arxiv",
      "dblp",
      "openalex",
      "semantic_scholar",
      "crossref",
      "pubmed",
      "biorxiv",
    ]);
    expect(captured.searchInput?.yearFrom).toBe(2022);
    expect(captured.searchInput?.yearTo).toBe(2025);

    expect(screen.getByText("FlashAttention-3: Fast and Accurate Attention")).toBeInTheDocument();
    expect(screen.getByText("In vivo CRISPR-Cas9 therapeutic editing")).toBeInTheDocument();
    expect(screen.getByText("PMID: 38123456")).toBeInTheDocument();
    expect(
      screen.getByText("Single-cell foundation models for spatial transcriptomics"),
    ).toBeInTheDocument();
    expect(screen.getByText("DBLP (1)")).toBeInTheDocument();
    expect(screen.getByText("PubMed (1)")).toBeInTheDocument();
    expect(screen.getByText("bioRxiv (1)")).toBeInTheDocument();
    expect(screen.getByText("Semantic Scholar unavailable")).toBeInTheDocument();

    // CS preset resets back to the 5 CS providers
    fireEvent.click(screen.getByTestId("research-preset-cs"));
    expect(screen.getByTestId("research-provider-dblp")).toBeChecked();
    expect(screen.getByTestId("research-provider-pubmed")).not.toBeChecked();
    expect(screen.getByTestId("research-provider-biorxiv")).not.toBeChecked();
  });

  it("supports federated 7-provider search and 1-click import inside PaperImportModal", async () => {
    const captured: {
      search: PaperSearchInput | null;
      create: Record<string, unknown> | null;
    } = { search: null, create: null };
    const onImported = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") {
        return [
          {
            id: "proj_bio",
            title: "Gene Editing Study",
            description: null,
            field: "Biomed",
            tags: [],
            status: "active",
            paperCount: 0,
            finishedCount: 0,
            createdAt: 1700000000000,
            updatedAt: 1700000000000,
          },
        ];
      }
      if (cmd === "research_paper_search") {
        captured.search = (args as { input: PaperSearchInput }).input;
        return {
          results: [SAMPLE_SEARCH_RESPONSE.results[1]],
          providerStatuses: [
            { provider: "pubmed", ok: true, resultCount: 1, errorCode: null, message: null },
          ],
        };
      }
      if (cmd === "research_paper_create") {
        captured.create = (args as { input: Record<string, unknown> }).input;
        return CREATED_PAPER;
      }
      return null;
    });

    renderWithProviders(
      <PaperImportModal
        isOpen={true}
        onClose={() => {}}
        defaultProjectId="proj_bio"
        onImported={onImported}
      />,
    );

    fireEvent.click(screen.getByTestId("paper-import-tab-search"));

    expect(screen.getByTestId("paper-import-provider-dblp")).toBeChecked();
    expect(screen.getByTestId("paper-import-provider-pubmed")).not.toBeChecked();
    expect(screen.getByTestId("paper-import-provider-biorxiv")).not.toBeChecked();

    fireEvent.click(screen.getByTestId("paper-import-provider-pubmed"));
    expect(screen.getByTestId("paper-import-provider-pubmed")).toBeChecked();

    fireEvent.change(screen.getByTestId("paper-import-search-input"), {
      target: { value: "CRISPR" },
    });
    fireEvent.click(screen.getByTestId("paper-import-search-submit"));

    await waitFor(() => {
      expect(screen.getByTestId("paper-import-hit-38123456")).toBeInTheDocument();
    });

    expect(captured.search?.providers).toContain("dblp");
    expect(captured.search?.providers).toContain("pubmed");

    fireEvent.click(screen.getByTestId("paper-import-hit-btn-38123456"));

    await waitFor(() => {
      expect(onImported).toHaveBeenCalledWith([CREATED_PAPER]);
    });
    expect(captured.create?.projectId).toBe("proj_bio");
    expect(captured.create?.sourceProvider).toBe("pubmed");
  });
});
