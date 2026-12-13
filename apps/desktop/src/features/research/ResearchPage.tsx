import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  BookmarkCheck,
  BookmarkPlus,
  BookOpen,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  FileUp,
  FolderKanban,
  GraduationCap,
  KeyRound,
  LayoutGrid,
  List,
  Loader2,
  Pencil,
  Plus,
  Search,
  Send,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";
import { ConfirmModal } from "@/components/ConfirmModal";
import { EmptyState, PageHeader } from "@/components/common";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { PaperImportModal } from "@/features/research/PaperImportModal";
import { useErrorText } from "@/lib/errors";
import { isSafePaperUrl, openExternalPaperUrl } from "@/lib/external";
import {
  api,
  type AcademicProviderId,
  type CitationExportFormat,
  type PaperIngestEvent,
  type PaperReadStatus,
  type PaperSearchResponse,
  type PaperSearchResult,
  type PaperView,
  type ResearchProjectStatus,
  type ResearchProjectView,
  type ZoteroPushResult,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

type ResearchTab = "search" | "library" | "projects";

const ALL_PROVIDERS: readonly AcademicProviderId[] = [
  "arxiv",
  "dblp",
  "openalex",
  "semantic_scholar",
  "crossref",
  "pubmed",
  "biorxiv",
] as const;

const DEFAULT_CS_PROVIDERS: readonly AcademicProviderId[] = [
  "arxiv",
  "dblp",
  "openalex",
  "semantic_scholar",
  "crossref",
] as const;

const BIOMED_PROVIDERS: readonly AcademicProviderId[] = ["pubmed", "biorxiv"] as const;

const READ_STATUSES: readonly PaperReadStatus[] = [
  "unread",
  "skimming",
  "reading",
  "finished",
  "revisit",
] as const;

const CITATION_FORMATS: readonly CitationExportFormat[] = [
  "bibtex",
  "ris",
  "apa",
  "gbt7714",
] as const;

export const LIBRARY_PAGE_SIZE = 20;

function sanitizeHttpPaperUrl(url: string | null | undefined): string | null {
  if (!isSafePaperUrl(url)) return null;
  const trimmed = url.trim();
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return null;
    if (parsed.username || parsed.password || !parsed.hostname) return null;
    return parsed.toString();
  } catch {
    return null;
  }
}

function parseTabParam(raw: string | null): ResearchTab {
  if (raw === "library" || raw === "projects" || raw === "search") return raw;
  return "search";
}

function parsePageParam(raw: string | null): number {
  if (!raw) return 0;
  const parsed = Number.parseInt(raw, 10);
  if (!Number.isFinite(parsed) || parsed <= 1) return 0;
  return parsed - 1;
}

export function ResearchPage() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();

  const activeTab = parseTabParam(searchParams.get("tab"));
  const setActiveTab = (tab: ResearchTab) => {
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.set("tab", tab);
        return next;
      },
      { replace: true },
    );
  };

  const urlLibPage = parsePageParam(searchParams.get("page"));
  const [libPage, setLibPageState] = useState<number>(() => urlLibPage);
  const lastUrlPageRef = useRef<number>(urlLibPage);
  const inFlightUrlPagesRef = useRef<number[]>([]);

  useEffect(() => {
    if (lastUrlPageRef.current === urlLibPage) return;
    lastUrlPageRef.current = urlLibPage;
    const matchIdx = inFlightUrlPagesRef.current.indexOf(urlLibPage);
    if (matchIdx >= 0) {
      inFlightUrlPagesRef.current.splice(0, matchIdx + 1);
      return;
    }
    setLibPageState(urlLibPage);
  }, [urlLibPage]);

  const setLibPage = useCallback((updater: number | ((prev: number) => number)) => {
    setLibPageState((current) => {
      const rawNext = typeof updater === "function" ? updater(current) : updater;
      return Number.isFinite(rawNext) ? Math.max(0, Math.floor(rawNext)) : 0;
    });
  }, []);

  useEffect(() => {
    const expectedParam = libPage > 0 ? String(libPage + 1) : null;
    if (searchParams.get("page") === expectedParam) return;
    if (parsePageParam(searchParams.get("page")) !== libPage) {
      inFlightUrlPagesRef.current.push(libPage);
    }
    setSearchParams(
      (prev) => {
        if (prev.get("page") === expectedParam) return prev;
        const next = new URLSearchParams(prev);
        if (expectedParam) {
          next.set("page", expectedParam);
        } else {
          next.delete("page");
        }
        return next;
      },
      { replace: true },
    );
  }, [libPage, searchParams, setSearchParams]);

  // Search tab state
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedProviders, setSelectedProviders] = useState<AcademicProviderId[]>([
    ...DEFAULT_CS_PROVIDERS,
  ]);
  const [yearFrom, setYearFrom] = useState("");
  const [yearTo, setYearTo] = useState("");
  const [openAccessOnly, setOpenAccessOnly] = useState(false);
  const [sortBy, setSortBy] = useState<"relevance" | "citations" | "year">("relevance");
  const [searchResponse, setSearchResponse] = useState<PaperSearchResponse | null>(null);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [s2PopoverOpen, setS2PopoverOpen] = useState(false);
  const [s2KeyInput, setS2KeyInput] = useState("");
  const [s2Notice, setS2Notice] = useState<string | null>(null);
  const [ingestingKey, setIngestingKey] = useState<string | null>(null);
  const [ingestStatusText, setIngestStatusText] = useState<string | null>(null);
  const [searchActionError, setSearchActionError] = useState<string | null>(null);

  // Library tab state
  const urlSearchQuery = searchParams.get("search") ?? "";
  const highlightedPaperId = searchParams.get("paperId");
  const [libViewMode, setLibViewMode] = useState<"card" | "list">("card");
  const [libSearch, setLibSearch] = useState(() => urlSearchQuery);
  const [debouncedLibSearch, setDebouncedLibSearch] = useState(() => urlSearchQuery.trim());
  const lastUrlSearchRef = useRef(urlSearchQuery);

  useEffect(() => {
    if (lastUrlSearchRef.current === urlSearchQuery) return;
    lastUrlSearchRef.current = urlSearchQuery;
    setLibSearch(urlSearchQuery);
    setDebouncedLibSearch(urlSearchQuery.trim());
  }, [urlSearchQuery]);

  useEffect(() => {
    const trimmed = libSearch.trim();
    if (!trimmed) {
      setDebouncedLibSearch("");
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedLibSearch(trimmed);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [libSearch]);
  const [libProjectId, setLibProjectId] = useState("");
  const [libReadStatus, setLibReadStatus] = useState<string>("");
  const [libTag, setLibTag] = useState("");
  const [libHasPdf, setLibHasPdf] = useState(false);
  const [selectedPaperIds, setSelectedPaperIds] = useState<string[]>([]);
  const [importModalOpen, setImportModalOpen] = useState(false);
  const [deletePaperTarget, setDeletePaperTarget] = useState<PaperView | null>(null);
  const [attachingPaperId, setAttachingPaperId] = useState<string | null>(null);
  const [libraryError, setLibraryError] = useState<string | null>(null);
  const [citationModalOpen, setCitationModalOpen] = useState(false);
  const [citationFormat, setCitationFormat] = useState<CitationExportFormat>("bibtex");
  const [includeCitationNotes, setIncludeCitationNotes] = useState(false);
  const [copiedCitations, setCopiedCitations] = useState(false);
  const [savingCitations, setSavingCitations] = useState(false);
  const [pushingZotero, setPushingZotero] = useState(false);
  const [zoteroPushResult, setZoteroPushResult] = useState<ZoteroPushResult | null>(null);
  const [citationSavePath, setCitationSavePath] = useState<string | null>(null);
  const [citationSaveError, setCitationSaveError] = useState<string | null>(null);

  // Projects tab state
  const [projectModal, setProjectModal] = useState<{
    mode: "create" | "edit";
    project?: ResearchProjectView;
  } | null>(null);
  const [projTitle, setProjTitle] = useState("");
  const [projField, setProjField] = useState("");
  const [projDesc, setProjDesc] = useState("");
  const [projTags, setProjTags] = useState("");
  const [projStatus, setProjStatus] = useState<ResearchProjectStatus>("active");
  const [deleteProjectTarget, setDeleteProjectTarget] = useState<ResearchProjectView | null>(null);
  const [projectError, setProjectError] = useState<string | null>(null);

  const s2KeyQuery = useQuery({
    queryKey: ["researchS2KeyStatus"],
    queryFn: () => api.researchS2KeyStatus(),
    retry: false,
  });

  const projectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
  });

  const libOffset = libPage * LIBRARY_PAGE_SIZE;
  const papersQuery = useQuery({
    queryKey: [
      "researchPapers",
      {
        projectId: libProjectId || null,
        readStatus: libReadStatus || null,
        tag: libTag.trim() || null,
        search: debouncedLibSearch || null,
        hasPdf: libHasPdf ? true : null,
        limit: LIBRARY_PAGE_SIZE,
        offset: libOffset,
      },
    ],
    queryFn: async () =>
      (await api.researchPaperList({
        projectId: libProjectId || null,
        readStatus: (libReadStatus || null) as PaperReadStatus | null,
        tag: libTag.trim() || null,
        search: debouncedLibSearch || null,
        hasPdf: libHasPdf ? true : null,
        limit: LIBRARY_PAGE_SIZE,
        offset: libOffset,
      })) ?? { items: [], total: 0 },
  });

  const libraryTotal = papersQuery.data?.total ?? 0;
  const libraryTotalPages = Math.max(1, Math.ceil(libraryTotal / LIBRARY_PAGE_SIZE));

  useEffect(() => {
    if (!papersQuery.data) return;
    const maxPage = Math.max(0, Math.ceil(papersQuery.data.total / LIBRARY_PAGE_SIZE) - 1);
    if (libPage > maxPage) {
      setLibPage(maxPage);
    }
  }, [papersQuery.data, libPage, setLibPage]);

  const hasSearchLibraryMatches = Boolean(
    activeTab === "search" && searchResponse?.results.some((r) => Boolean(r.inLibraryPaperId)),
  );
  const searchLibraryLookupQuery = useQuery({
    queryKey: ["researchPapers", { searchLookupUnfiltered: true }],
    queryFn: async () =>
      (await api.researchPaperList({ limit: 500, offset: 0 })) ?? { items: [], total: 0 },
    enabled: hasSearchLibraryMatches,
  });

  useEffect(() => {
    if (!citationModalOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !savingCitations && !pushingZotero) {
        setCitationModalOpen(false);
        setCitationSavePath(null);
        setCitationSaveError(null);
        setZoteroPushResult(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [citationModalOpen, pushingZotero, savingCitations]);

  const searchMutation = useMutation({
    mutationFn: () =>
      api.researchPaperSearch({
        query: searchQuery.trim(),
        providers: selectedProviders.length > 0 ? selectedProviders : null,
        yearFrom: yearFrom.trim() ? Number.parseInt(yearFrom.trim(), 10) || null : null,
        yearTo: yearTo.trim() ? Number.parseInt(yearTo.trim(), 10) || null : null,
        openAccessOnly,
        sortBy,
        limit: 20,
      }),
    onMutate: () => {
      setSearchError(null);
      setSearchActionError(null);
    },
    onSuccess: (res) => setSearchResponse(res),
    onError: (err) => setSearchError(errorText(err)),
  });

  const s2KeyMutation = useMutation({
    mutationFn: (apiKey: string | null) => api.researchS2KeySet(apiKey),
    onSuccess: async (res) => {
      setS2KeyInput("");
      setS2PopoverOpen(false);
      setS2Notice(res.hasKey ? t("research.search.s2KeySaved") : t("research.search.s2KeyCleared"));
      await qc.invalidateQueries({ queryKey: ["researchS2KeyStatus"] });
    },
    onError: (err) => setSearchActionError(errorText(err)),
  });

  const bookmarkMutation = useMutation({
    mutationFn: async (item: PaperSearchResult) =>
      api.researchPaperCreate({
        title: item.title,
        authors: item.authors,
        abstractText: item.abstractText,
        year: item.year,
        venue: item.venue,
        doi: item.doi,
        arxivId: item.arxivId,
        openalexId: item.openalexId,
        s2Id: item.s2Id,
        url: sanitizeHttpPaperUrl(item.url),
        pdfUrl: sanitizeHttpPaperUrl(item.pdfUrl),
        isOpenAccess: item.isOpenAccess,
        citationCount: item.citationCount,
        referenceCount: item.referenceCount,
        bibtexRaw: item.bibtexRaw,
        sourceProvider: item.sourceProvider,
      }),
    onMutate: () => setSearchActionError(null),
    onSuccess: async (created, item) => {
      setSearchResponse((prev) =>
        prev
          ? {
              ...prev,
              results: prev.results.map((r) =>
                r.externalId === item.externalId && r.sourceProvider === item.sourceProvider
                  ? { ...r, inLibraryPaperId: created.id }
                  : r,
              ),
            }
          : prev,
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
        qc.invalidateQueries({ queryKey: ["citationGraph"] }),
      ]);
    },
    onError: (err) => setSearchActionError(errorText(err)),
  });

  const handleIngestFromSearch = async (item: PaperSearchResult) => {
    const safePdfUrl = sanitizeHttpPaperUrl(item.pdfUrl);
    if (ingestingKey || !safePdfUrl) return;
    setIngestingKey(item.externalId);
    setIngestStatusText(null);
    setSearchActionError(null);
    try {
      let paperId = item.inLibraryPaperId;
      if (!paperId) {
        const created = await api.researchPaperCreate({
          title: item.title,
          authors: item.authors,
          abstractText: item.abstractText,
          year: item.year,
          venue: item.venue,
          doi: item.doi,
          arxivId: item.arxivId,
          openalexId: item.openalexId,
          s2Id: item.s2Id,
          url: sanitizeHttpPaperUrl(item.url),
          pdfUrl: safePdfUrl,
          isOpenAccess: item.isOpenAccess,
          citationCount: item.citationCount,
          referenceCount: item.referenceCount,
          bibtexRaw: item.bibtexRaw,
          sourceProvider: item.sourceProvider,
        });
        paperId = created.id;
      }

      const updated = await api.researchPaperIngestPdf(
        { paperId, pdfUrl: safePdfUrl },
        (ev: PaperIngestEvent) => {
          if (ev.type === "downloading") {
            if (ev.totalBytes && ev.totalBytes > 0) {
              const pct = Math.min(100, Math.round((ev.bytesReceived / ev.totalBytes) * 100));
              setIngestStatusText(t("research.search.downloadingProgress", { pct }));
            } else {
              setIngestStatusText(
                t("research.search.downloadingBytes", {
                  kb: Math.max(1, Math.round(ev.bytesReceived / 1024)),
                }),
              );
            }
          } else if (ev.type === "importing") {
            setIngestStatusText(
              t("research.search.importingStage", {
                stage: ev.stage,
                done: ev.done,
                total: ev.total,
              }),
            );
          }
        },
      );

      setSearchResponse((prev) =>
        prev
          ? {
              ...prev,
              results: prev.results.map((r) =>
                r.externalId === item.externalId && r.sourceProvider === item.sourceProvider
                  ? { ...r, inLibraryPaperId: updated.id }
                  : r,
              ),
            }
          : prev,
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["citationGraph"] }),
      ]);
    } catch (err) {
      setSearchActionError(errorText(err));
    } finally {
      setIngestingKey(null);
      setIngestStatusText(null);
    }
  };

  const updatePaperMutation = useMutation({
    mutationFn: (input: { id: string; readStatus?: PaperReadStatus; rating?: number }) =>
      api.researchPaperUpdate(input),
    onMutate: () => setLibraryError(null),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
      ]);
    },
    onError: (err) => setLibraryError(errorText(err)),
  });

  const deletePaperMutation = useMutation({
    mutationFn: (id: string) => api.researchPaperDelete(id),
    onMutate: () => setLibraryError(null),
    onSuccess: async (_res, id) => {
      setDeletePaperTarget(null);
      setSelectedPaperIds((prev) => prev.filter((x) => x !== id));
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
      ]);
    },
    onError: (err) => {
      setLibraryError(errorText(err));
      setDeletePaperTarget(null);
    },
  });

  const attachLocalPdf = async (paper: PaperView) => {
    if (attachingPaperId) return;
    setLibraryError(null);
    setAttachingPaperId(paper.id);
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: "PDF", extensions: ["pdf"] }],
      });
      if (typeof picked !== "string" || !picked.trim()) return;
      await api.researchPaperImportLocalPdf({
        path: picked.trim(),
        paperId: paper.id,
      });
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchProjects"] }),
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["citationGraph"] }),
      ]);
    } catch (err) {
      setLibraryError(errorText(err));
    } finally {
      setAttachingPaperId(null);
    }
  };

  const citationExportQuery = useQuery({
    queryKey: [
      "researchCitationsExport",
      selectedPaperIds,
      citationFormat,
      includeCitationNotes,
    ],
    queryFn: () =>
      api.researchCitationsExport({
        paperIds: selectedPaperIds,
        format: citationFormat,
        ...(includeCitationNotes ? { includeNotes: true } : {}),
      }),
    enabled: citationModalOpen && selectedPaperIds.length > 0,
  });

  const upsertProjectMutation = useMutation({
    mutationFn: () =>
      api.researchProjectUpsert({
        id: projectModal?.project?.id ?? null,
        title: projTitle.trim(),
        field: projField.trim() || null,
        description: projDesc.trim() || null,
        tags: projTags
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        status: projStatus,
      }),
    onMutate: () => setProjectError(null),
    onSuccess: async () => {
      setProjectModal(null);
      await qc.invalidateQueries({ queryKey: ["researchProjects"] });
    },
    onError: (err) => setProjectError(errorText(err)),
  });

  useEffect(() => {
    if (!projectModal) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !upsertProjectMutation.isPending) {
        setProjectModal(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [projectModal, upsertProjectMutation.isPending]);

  const deleteProjectMutation = useMutation({
    mutationFn: (id: string) => api.researchProjectDelete(id),
    onMutate: () => setProjectError(null),
    onSuccess: async (_res, id) => {
      setDeleteProjectTarget(null);
      if (libProjectId === id) {
        setLibProjectId("");
        setLibPage(0);
      }
      await qc.invalidateQueries({ queryKey: ["researchProjects"] });
    },
    onError: (err) => {
      setProjectError(errorText(err));
      setDeleteProjectTarget(null);
    },
  });

  const libraryPapers = useMemo(() => papersQuery.data?.items ?? [], [papersQuery.data]);
  const libraryPaperById = useMemo(() => {
    const map = new Map<string, PaperView>();
    for (const p of libraryPapers) map.set(p.id, p);
    for (const p of searchLibraryLookupQuery.data?.items ?? []) map.set(p.id, p);
    return map;
  }, [libraryPapers, searchLibraryLookupQuery.data]);

  const toggleProvider = (provider: AcademicProviderId) => {
    setSelectedProviders((prev) =>
      prev.includes(provider)
        ? prev.filter((p) => p !== provider)
        : [...prev, provider],
    );
  };

  const biomedEnabled = BIOMED_PROVIDERS.every((p) => selectedProviders.includes(p));

  const toggleBiomedProviders = () => {
    setSelectedProviders((prev) => {
      if (BIOMED_PROVIDERS.every((p) => prev.includes(p))) {
        return prev.filter((p) => !BIOMED_PROVIDERS.includes(p));
      }
      return Array.from(new Set([...prev, ...BIOMED_PROVIDERS]));
    });
  };

  const applyCsDefaultProviders = () => {
    setSelectedProviders([...DEFAULT_CS_PROVIDERS]);
  };

  const handleSearchSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!searchQuery.trim() || searchMutation.isPending) return;
    searchMutation.mutate();
  };

  const openCreateProjectModal = () => {
    setProjectError(null);
    setProjTitle("");
    setProjField("");
    setProjDesc("");
    setProjTags("");
    setProjStatus("active");
    setProjectModal({ mode: "create" });
  };

  const openEditProjectModal = (proj: ResearchProjectView) => {
    setProjectError(null);
    setProjTitle(proj.title);
    setProjField(proj.field ?? "");
    setProjDesc(proj.description ?? "");
    setProjTags(proj.tags.join(", "));
    setProjStatus(proj.status);
    setProjectModal({ mode: "edit", project: proj });
  };

  const allLibrarySelected =
    libraryPapers.length > 0 && libraryPapers.every((p) => selectedPaperIds.includes(p.id));

  const toggleSelectAllLibrary = () => {
    const pageIds = libraryPapers.map((p) => p.id);
    if (allLibrarySelected) {
      const pageIdSet = new Set(pageIds);
      setSelectedPaperIds((prev) => prev.filter((id) => !pageIdSet.has(id)));
    } else {
      setSelectedPaperIds((prev) => Array.from(new Set([...prev, ...pageIds])));
    }
  };

  const handleSaveCitationsFile = async () => {
    if (savingCitations || selectedPaperIds.length === 0) return;
    setCitationSaveError(null);
    setCitationSavePath(null);
    setSavingCitations(true);
    const ext =
      citationFormat === "bibtex" ? "bib" : citationFormat === "ris" ? "ris" : "txt";
    try {
      const outputPath = await save({
        defaultPath: `knowstar-citations.${ext}`,
        filters: [{ name: citationFormat.toUpperCase(), extensions: [ext] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;
      const targetPath = outputPath.trim();
      await api.researchCitationsExport({
        paperIds: selectedPaperIds,
        format: citationFormat,
        outputPath: targetPath,
        ...(includeCitationNotes ? { includeNotes: true } : {}),
      });
      setCitationSavePath(targetPath);
    } catch (err) {
      setCitationSaveError(errorText(err));
    } finally {
      setSavingCitations(false);
    }
  };

  const handlePushToZotero = async () => {
    if (pushingZotero || selectedPaperIds.length === 0) return;
    setCitationSaveError(null);
    setZoteroPushResult(null);
    setPushingZotero(true);
    try {
      const res = await api.researchZoteroPushPapers({
        paperIds: selectedPaperIds,
        ...(includeCitationNotes ? { includeNotes: true } : {}),
      });
      setZoteroPushResult(res);
    } catch (err) {
      setCitationSaveError(errorText(err));
    } finally {
      setPushingZotero(false);
    }
  };

  const handleSaveFallbackRis = async () => {
    if (savingCitations || selectedPaperIds.length === 0) return;
    setCitationSaveError(null);
    setCitationSavePath(null);
    setSavingCitations(true);
    try {
      const outputPath = await save({
        defaultPath: "knowstar-zotero.ris",
        filters: [{ name: "RIS", extensions: ["ris"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;
      const targetPath = outputPath.trim();
      await api.researchCitationsExport({
        paperIds: selectedPaperIds,
        format: "ris",
        outputPath: targetPath,
        ...(includeCitationNotes ? { includeNotes: true } : {}),
      });
      setCitationSavePath(targetPath);
    } catch (err) {
      setCitationSaveError(errorText(err));
    } finally {
      setSavingCitations(false);
    }
  };

  const handleCopyCitations = async () => {
    const content = citationExportQuery.data?.content;
    if (!content || !navigator.clipboard?.writeText) return;
    try {
      await navigator.clipboard.writeText(content);
      setCopiedCitations(true);
      window.setTimeout(() => setCopiedCitations(false), 1800);
    } catch (err) {
      setCitationSaveError(errorText(err));
    }
  };

  return (
    <div className="space-y-6" data-testid="research-page">
      <PageHeader
        title={t("research.title")}
        description={t("research.desc")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="research-import-btn"
              onClick={() => setImportModalOpen(true)}
            >
              <FileUp className="size-4" />
              {t("research.library.importBtn")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="research-project-create-btn"
              onClick={openCreateProjectModal}
            >
              <Plus className="size-4" />
              {t("research.projects.create")}
            </Button>
          </div>
        }
      />

      {/* Top Tabs */}
      <div
        role="tablist"
        className="ks-glass-surface inline-flex rounded-xl border border-[var(--ks-glass-border)] p-1 text-sm"
      >
        {(["search", "library", "projects"] as const).map((tabKey) => (
          <button
            key={tabKey}
            type="button"
            role="tab"
            aria-selected={activeTab === tabKey}
            data-testid={`research-tab-${tabKey}`}
            onClick={() => setActiveTab(tabKey)}
            className={cn(
              "rounded-lg px-3.5 py-1.5 font-medium transition-colors",
              activeTab === tabKey
                ? "ks-glass-pill text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {t(`research.tabs.${tabKey}`)}
          </button>
        ))}
      </div>

      {/* TAB 1: SEARCH PAPERS */}
      {activeTab === "search" && (
        <div className="space-y-4" data-testid="research-search-tab">
          <Card>
            <CardContent className="space-y-3 pt-5">
              <form onSubmit={handleSearchSubmit} className="flex flex-wrap gap-2">
                <div className="relative min-w-[240px] flex-1">
                  <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
                  <Input
                    data-testid="research-search-input"
                    className="pl-9"
                    value={searchQuery}
                    onChange={(e) => setSearchQuery(e.target.value)}
                    placeholder={t("research.search.queryPlaceholder")}
                  />
                </div>
                <Button
                  type="submit"
                  data-testid="research-search-submit"
                  disabled={!searchQuery.trim() || searchMutation.isPending}
                >
                  {searchMutation.isPending ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <Search className="size-4" />
                  )}
                  {searchMutation.isPending
                    ? t("research.search.searching")
                    : t("research.search.submit")}
                </Button>

                <div className="relative">
                  <Button
                    type="button"
                    variant="outline"
                    data-testid="research-s2-key-btn"
                    onClick={() => {
                      setS2Notice(null);
                      setS2PopoverOpen((v) => !v);
                    }}
                  >
                    <KeyRound className="size-4" />
                    <span>{t("research.search.s2KeyBtn")}</span>
                    <Badge
                      className={cn(
                        "ml-1 text-[10px]",
                        s2KeyQuery.data?.hasKey
                          ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                          : "bg-muted text-muted-foreground",
                      )}
                    >
                      {s2KeyQuery.data?.hasKey
                        ? t("research.search.s2KeyConfigured")
                        : t("research.search.s2KeyUnconfigured")}
                    </Badge>
                  </Button>

                  {s2PopoverOpen && (
                    <div
                      role="dialog"
                      data-testid="research-s2-key-popover"
                      className="ks-glass-dense absolute right-0 top-full z-40 mt-2 w-80 space-y-2.5 rounded-2xl border border-[var(--ks-glass-border)] p-3.5 text-xs shadow-lg"
                    >
                      <div className="flex items-center justify-between">
                        <span className="font-semibold">{t("research.search.s2KeyTitle")}</span>
                        <button
                          type="button"
                          aria-label={t("common.close")}
                          onClick={() => setS2PopoverOpen(false)}
                          className="rounded p-0.5 text-muted-foreground hover:bg-accent"
                        >
                          <X className="size-3.5" />
                        </button>
                      </div>
                      <p className="text-[11px] text-muted-foreground">
                        {t("research.search.s2KeyDesc")}
                      </p>
                      <Input
                        type="password"
                        data-testid="research-s2-key-input"
                        value={s2KeyInput}
                        onChange={(e) => setS2KeyInput(e.target.value)}
                        placeholder={t("research.search.s2KeyPlaceholder")}
                        className="h-8 text-xs"
                      />
                      <div className="flex justify-between gap-2">
                        {s2KeyQuery.data?.hasKey ? (
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            data-testid="research-s2-key-clear"
                            disabled={s2KeyMutation.isPending}
                            onClick={() => s2KeyMutation.mutate(null)}
                          >
                            {t("research.search.s2KeyClear")}
                          </Button>
                        ) : (
                          <span />
                        )}
                        <Button
                          type="button"
                          size="sm"
                          data-testid="research-s2-key-save"
                          disabled={!s2KeyInput.trim() || s2KeyMutation.isPending}
                          onClick={() => s2KeyMutation.mutate(s2KeyInput.trim())}
                        >
                          {t("common.save")}
                        </Button>
                      </div>
                    </div>
                  )}
                </div>
              </form>

              <div className="flex flex-wrap items-center justify-between gap-3 text-xs">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-muted-foreground">
                    {t("research.search.providersLabel")}:
                  </span>
                  {ALL_PROVIDERS.map((prov) => {
                    const checked = selectedProviders.includes(prov);
                    return (
                      <label
                        key={prov}
                        className={cn(
                          "inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-1 transition-colors",
                          checked
                            ? "border-primary/50 bg-primary/10 font-medium text-primary"
                            : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:bg-accent/40 hover:text-foreground",
                        )}
                      >
                        <input
                          type="checkbox"
                          data-testid={`research-provider-${prov}`}
                          checked={checked}
                          onChange={() => toggleProvider(prov)}
                          className="size-3.5 accent-primary"
                        />
                        <span>{t(`p2Providers.names.${prov}`)}</span>
                      </label>
                    );
                  })}
                  <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />
                  <button
                    type="button"
                    data-testid="research-preset-cs"
                    onClick={applyCsDefaultProviders}
                    className="rounded-full border border-border bg-muted/40 px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  >
                    {t("p2Providers.presets.csDefault")}
                  </button>
                  <button
                    type="button"
                    data-testid="research-preset-biomed"
                    onClick={toggleBiomedProviders}
                    className={cn(
                      "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                      biomedEnabled
                        ? "border-emerald-500/50 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                        : "border-border bg-muted/40 text-muted-foreground hover:bg-accent hover:text-foreground",
                    )}
                  >
                    {biomedEnabled
                      ? t("p2Providers.presets.biomedActive")
                      : t("p2Providers.presets.toggleBiomed")}
                  </button>
                </div>

                <div
                  className="flex flex-wrap items-center gap-2"
                  title={t("p2Providers.yearFilterHint")}
                >
                  <Input
                    type="number"
                    data-testid="research-search-year-from"
                    value={yearFrom}
                    onChange={(e) => setYearFrom(e.target.value)}
                    placeholder={t("research.search.yearFrom")}
                    className="h-8 w-24 text-xs"
                  />
                  <Input
                    type="number"
                    data-testid="research-search-year-to"
                    value={yearTo}
                    onChange={(e) => setYearTo(e.target.value)}
                    placeholder={t("research.search.yearTo")}
                    className="h-8 w-24 text-xs"
                  />
                  <label className="inline-flex cursor-pointer items-center gap-1.5 px-1">
                    <input
                      type="checkbox"
                      data-testid="research-search-oa-only"
                      checked={openAccessOnly}
                      onChange={(e) => setOpenAccessOnly(e.target.checked)}
                      className="size-3.5 accent-primary"
                    />
                    <span>{t("research.search.openAccessOnly")}</span>
                  </label>
                  <Select
                    data-testid="research-search-sort"
                    value={sortBy}
                    onChange={(e) =>
                      setSortBy(e.target.value as "relevance" | "citations" | "year")
                    }
                    className="h-8 w-28 text-xs"
                  >
                    <option value="relevance">{t("research.search.sortOptions.relevance")}</option>
                    <option value="citations">{t("research.search.sortOptions.citations")}</option>
                    <option value="year">{t("research.search.sortOptions.year")}</option>
                  </Select>
                </div>
              </div>
            </CardContent>
          </Card>

          {s2Notice && (
            <div
              role="status"
              className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
            >
              {s2Notice}
            </div>
          )}

          {(searchError || searchActionError) && (
            <div
              role="alert"
              data-testid="research-search-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {searchError ?? searchActionError}
            </div>
          )}

          {searchResponse && searchResponse.providerStatuses.length > 0 && (
            <div
              className="flex flex-wrap items-center gap-2 text-xs"
              data-testid="research-provider-statuses"
            >
              {searchResponse.providerStatuses.map((st) => (
                <Badge
                  key={st.provider}
                  className={
                    st.ok
                      ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                      : "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300"
                  }
                >
                  {st.ok
                    ? t("research.search.providerOk", {
                        provider: t(`p2Providers.names.${st.provider}`),
                        count: st.resultCount,
                      })
                    : t("research.search.providerFailed", {
                        provider: t(`p2Providers.names.${st.provider}`),
                      })}
                </Badge>
              ))}
            </div>
          )}

          {!searchResponse ? (
            <EmptyState
              icon={GraduationCap}
              title={t("research.tabs.search")}
              description={t("p2Providers.idleHint")}
            />
          ) : searchResponse.results.length === 0 ? (
            <EmptyState
              icon={Search}
              title={t("research.tabs.search")}
              description={t("research.search.empty")}
            />
          ) : (
            <div className="space-y-3" data-testid="research-search-results">
              {searchResponse.results.map((item) => {
                const libPaper = item.inLibraryPaperId
                  ? libraryPaperById.get(item.inLibraryPaperId)
                  : undefined;
                const isIngestingThis = ingestingKey === item.externalId;
                return (
                  <Card
                    key={`${item.sourceProvider}:${item.externalId}`}
                    data-testid={`search-result-${item.externalId}`}
                  >
                    <CardHeader className="pb-2">
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 space-y-1">
                          <CardTitle className="text-base leading-snug">{item.title}</CardTitle>
                          <CardDescription className="text-xs">
                            {[
                              item.authors.slice(0, 5).join(", "),
                              item.venue,
                              item.year ? String(item.year) : null,
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </CardDescription>
                        </div>
                        <div className="flex flex-wrap items-center gap-1.5">
                          {item.sources.map((src) => (
                            <Badge key={src} className="bg-muted text-[10px]">
                              {t(`p2Providers.names.${src}`)}
                            </Badge>
                          ))}
                          {item.isOpenAccess && (
                            <Badge className="border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                              {t("research.search.openAccessBadge")}
                            </Badge>
                          )}
                          {item.inLibraryPaperId && (
                            <Badge className="border-primary/40 bg-primary/10 text-[10px] text-primary">
                              {t("research.search.inLibraryBadge")}
                            </Badge>
                          )}
                        </div>
                      </div>
                    </CardHeader>
                    <CardContent className="space-y-3 text-xs">
                      {item.abstractText && (
                        <p className="line-clamp-3 leading-5 text-muted-foreground">
                          {item.abstractText}
                        </p>
                      )}

                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-2 text-muted-foreground">
                          <span>
                            {t("research.search.citationsCount", { count: item.citationCount })}
                          </span>
                          <span>·</span>
                          <span>
                            {t("research.search.referencesCount", { count: item.referenceCount })}
                          </span>
                          {item.doi && <span className="font-mono">DOI: {item.doi}</span>}
                          {item.arxivId && (
                            <span className="font-mono">arXiv: {item.arxivId}</span>
                          )}
                          {item.sourceProvider === "pubmed" && /^\d+$/.test(item.externalId) && (
                            <span className="font-mono">PMID: {item.externalId}</span>
                          )}
                        </div>

                        <div className="flex flex-wrap items-center gap-2">
                          {item.inLibraryPaperId ? (
                            <Badge className="border-primary/30 bg-primary/10 text-primary">
                              <BookmarkCheck className="mr-1 size-3" />
                              {t("research.search.bookmarked")}
                            </Badge>
                          ) : (
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              data-testid={`search-bookmark-${item.externalId}`}
                              disabled={bookmarkMutation.isPending}
                              onClick={() => bookmarkMutation.mutate(item)}
                            >
                              <BookmarkPlus className="size-3.5" />
                              {t("research.search.bookmark")}
                            </Button>
                          )}

                          {libPaper?.materialId ? (
                            <Link
                              to={`/reader/${libPaper.materialId}`}
                              className={buttonVariants({ size: "sm" })}
                            >
                              <BookOpen className="size-3.5" />
                              {t("research.search.openReader")}
                            </Link>
                          ) : sanitizeHttpPaperUrl(item.pdfUrl) ? (
                            <Button
                              type="button"
                              size="sm"
                              data-testid={`search-ingest-${item.externalId}`}
                              disabled={Boolean(ingestingKey)}
                              onClick={() => void handleIngestFromSearch(item)}
                            >
                              {isIngestingThis ? (
                                <Loader2 className="size-3.5 animate-spin" />
                              ) : (
                                <Download className="size-3.5" />
                              )}
                              {isIngestingThis
                                ? ingestStatusText ?? t("research.search.ingesting")
                                : t("research.search.ingestPdf")}
                            </Button>
                          ) : null}

                          {sanitizeHttpPaperUrl(item.url) && (
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              data-testid={`search-external-${item.externalId}`}
                              onClick={() => void openExternalPaperUrl(item.url!)}
                            >
                              <ExternalLink className="size-3.5" />
                              {t("research.search.openExternal")}
                            </Button>
                          )}
                        </div>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* TAB 2: LITERATURE LIBRARY */}
      {activeTab === "library" && (
        <div className="space-y-4" data-testid="research-library-tab">
          <Card>
            <CardContent className="space-y-3 pt-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid="library-select-all-btn"
                    disabled={libraryPapers.length === 0}
                    onClick={toggleSelectAllLibrary}
                  >
                    {allLibrarySelected
                      ? t("research.library.deselectAll")
                      : t("research.library.selectAll")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-testid="library-export-citations-btn"
                    disabled={selectedPaperIds.length === 0}
                    onClick={() => setCitationModalOpen(true)}
                  >
                    <Download className="size-3.5" />
                    {t("research.library.exportCitations", {
                      count: selectedPaperIds.length,
                    })}
                  </Button>
                  <span className="text-xs text-muted-foreground">
                    {t("research.library.totalCount", {
                      count: papersQuery.data?.total ?? 0,
                    })}
                  </span>
                </div>

                <div className="flex items-center gap-1">
                  <Button
                    type="button"
                    variant={libViewMode === "card" ? "secondary" : "ghost"}
                    size="icon"
                    aria-label={t("research.library.viewCard")}
                    data-testid="library-view-card"
                    onClick={() => setLibViewMode("card")}
                  >
                    <LayoutGrid className="size-4" />
                  </Button>
                  <Button
                    type="button"
                    variant={libViewMode === "list" ? "secondary" : "ghost"}
                    size="icon"
                    aria-label={t("research.library.viewList")}
                    data-testid="library-view-list"
                    onClick={() => setLibViewMode("list")}
                  >
                    <List className="size-4" />
                  </Button>
                </div>
              </div>

              <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-5">
                <Input
                  data-testid="library-search-input"
                  value={libSearch}
                  onChange={(e) => {
                    setLibSearch(e.target.value);
                    setLibPage(0);
                  }}
                  placeholder={t("research.library.searchPlaceholder")}
                  className="lg:col-span-2"
                />
                <Select
                  data-testid="library-project-filter"
                  value={libProjectId}
                  onChange={(e) => {
                    setLibProjectId(e.target.value);
                    setLibPage(0);
                  }}
                >
                  <option value="">{t("research.library.allProjects")}</option>
                  {(projectsQuery.data ?? []).map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.title}
                    </option>
                  ))}
                </Select>
                <Select
                  data-testid="library-status-filter"
                  value={libReadStatus}
                  onChange={(e) => {
                    setLibReadStatus(e.target.value);
                    setLibPage(0);
                  }}
                >
                  <option value="">{t("research.library.allStatuses")}</option>
                  {READ_STATUSES.map((st) => (
                    <option key={st} value={st}>
                      {t(`research.library.readStatuses.${st}`)}
                    </option>
                  ))}
                </Select>
                <div className="flex items-center gap-2">
                  <Input
                    data-testid="library-tag-filter"
                    value={libTag}
                    onChange={(e) => {
                      setLibTag(e.target.value);
                      setLibPage(0);
                    }}
                    placeholder={t("research.library.tagPlaceholder")}
                  />
                </div>
              </div>
              <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  data-testid="library-has-pdf-filter"
                  checked={libHasPdf}
                  onChange={(e) => {
                    setLibHasPdf(e.target.checked);
                    setLibPage(0);
                  }}
                  className="size-3.5 accent-primary"
                />
                <span>{t("research.library.hasPdfOnly")}</span>
              </label>
            </CardContent>
          </Card>

          {(papersQuery.error || libraryError) && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {libraryError ?? errorText(papersQuery.error)}
            </div>
          )}

          {papersQuery.isLoading || (libraryTotal > 0 && libPage >= libraryTotalPages) ? (
            <div className="py-10 text-center text-sm text-muted-foreground">
              {t("common.loading")}
            </div>
          ) : papersQuery.isError ? null : libraryPapers.length === 0 ? (
            <EmptyState
              icon={BookOpen}
              title={t("research.library.empty")}
              description={t("research.library.emptyDesc")}
              action={
                <Button type="button" size="sm" onClick={() => setImportModalOpen(true)}>
                  <FileUp className="size-4" />
                  {t("research.library.importBtn")}
                </Button>
              }
            />
          ) : (
            <>
              <div
                data-testid="research-library-list"
                className={cn(
                  libViewMode === "card" ? "grid gap-3 md:grid-cols-2" : "space-y-2",
                )}
              >
              {libraryPapers.map((paper) => {
                const checked = selectedPaperIds.includes(paper.id);
                return (
                  <Card
                    key={paper.id}
                    data-testid={`library-paper-${paper.id}`}
                    className={cn(
                      highlightedPaperId === paper.id && "border-primary ring-2 ring-primary/45",
                    )}
                  >
                    <CardContent className="space-y-2.5 pt-4 text-xs">
                      <div className="flex items-start justify-between gap-2">
                        <label className="flex min-w-0 flex-1 cursor-pointer items-start gap-2.5">
                          <input
                            type="checkbox"
                            data-testid={`library-select-${paper.id}`}
                            checked={checked}
                            onChange={() =>
                              setSelectedPaperIds((prev) =>
                                prev.includes(paper.id)
                                  ? prev.filter((id) => id !== paper.id)
                                  : [...prev, paper.id],
                              )
                            }
                            className="mt-1 size-4 shrink-0 accent-primary"
                          />
                          <div className="min-w-0 space-y-0.5">
                            <div className="line-clamp-2 text-sm font-semibold text-foreground">
                              {paper.title}
                            </div>
                            <div className="truncate text-muted-foreground">
                              {[
                                paper.authors.slice(0, 4).join(", "),
                                paper.venue,
                                paper.year ? String(paper.year) : null,
                              ]
                                .filter(Boolean)
                                .join(" · ")}
                            </div>
                          </div>
                        </label>

                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.delete")}
                          data-testid={`library-delete-${paper.id}`}
                          onClick={() => setDeletePaperTarget(paper)}
                        >
                          <Trash2 className="size-4 text-destructive" />
                        </Button>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        {paper.materialId ? (
                          <Badge className="border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                            {paper.materialParseStatus === "ready"
                              ? t("research.library.hasPdfBadge")
                              : t("research.library.parseStatusBadge", {
                                  status: paper.materialParseStatus ?? "pending",
                                })}
                          </Badge>
                        ) : (
                          <Badge className="bg-muted text-[10px] text-muted-foreground">
                            {t("research.library.metadataOnlyBadge")}
                          </Badge>
                        )}
                        <Badge className="bg-muted text-[10px]">
                          {t("research.library.notesCount", { count: paper.noteCount })}
                        </Badge>
                        {paper.tags.map((tag) => (
                          <Badge key={tag} className="ks-glass-surface text-[10px]">
                            #{tag}
                          </Badge>
                        ))}
                      </div>

                      <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                        <div className="flex items-center gap-2">
                          <Select
                            aria-label={t("research.library.readStatusLabel")}
                            data-testid={`library-status-${paper.id}`}
                            value={paper.readStatus}
                            onChange={(e) =>
                              updatePaperMutation.mutate({
                                id: paper.id,
                                readStatus: e.target.value as PaperReadStatus,
                              })
                            }
                            className="h-7 w-28 text-xs"
                          >
                            {READ_STATUSES.map((st) => (
                              <option key={st} value={st}>
                                {t(`research.library.readStatuses.${st}`)}
                              </option>
                            ))}
                          </Select>

                          <div className="flex items-center gap-0.5">
                            {[1, 2, 3, 4, 5].map((star) => (
                              <button
                                key={star}
                                type="button"
                                aria-label={t("research.library.ratingAria", { stars: star })}
                                data-testid={`library-rating-${paper.id}-${star}`}
                                onClick={() =>
                                  updatePaperMutation.mutate({
                                    id: paper.id,
                                    rating: paper.rating === star ? 0 : star,
                                  })
                                }
                                className="rounded p-0.5 hover:bg-accent"
                              >
                                <Star
                                  className={cn(
                                    "size-3.5",
                                    star <= paper.rating
                                      ? "fill-amber-500 text-amber-500"
                                      : "text-muted-foreground/40",
                                  )}
                                />
                              </button>
                            ))}
                          </div>
                        </div>

                        <div className="flex items-center gap-1.5">
                          {paper.materialId ? (
                            <Link
                              to={`/reader/${paper.materialId}`}
                              data-testid={`library-open-reader-${paper.id}`}
                              className={buttonVariants({ size: "sm" })}
                            >
                              <BookOpen className="size-3.5" />
                              {t("research.search.openReader")}
                            </Link>
                          ) : (
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              disabled={Boolean(attachingPaperId)}
                              onClick={() => void attachLocalPdf(paper)}
                            >
                              {attachingPaperId === paper.id ? (
                                <Loader2 className="size-3.5 animate-spin" />
                              ) : (
                                <FileUp className="size-3.5" />
                              )}
                              {t("research.library.attachLocalPdf")}
                            </Button>
                          )}
                          {sanitizeHttpPaperUrl(paper.url) && (
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              aria-label={t("research.search.openExternal")}
                              onClick={() => void openExternalPaperUrl(paper.url!)}
                            >
                              <ExternalLink className="size-3.5" />
                            </Button>
                          )}
                        </div>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
              </div>
              {libraryTotalPages > 1 && (
                <div
                  data-testid="library-pagination"
                  className="ks-glass-surface flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--ks-glass-border)] px-4 py-2.5 text-xs"
                >
                  <span className="text-muted-foreground" data-testid="library-pagination-range">
                    {t("research.library.showingRange", {
                      start: libOffset + 1,
                      end: libOffset + libraryPapers.length,
                      total: libraryTotal,
                    })}
                  </span>
                  <div className="flex items-center gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      data-testid="library-page-prev"
                      disabled={libPage <= 0}
                      onClick={() => setLibPage((p) => Math.max(0, p - 1))}
                    >
                      <ChevronLeft className="size-3.5" />
                      {t("research.library.prevPage")}
                    </Button>
                    <span
                      className="min-w-[84px] text-center font-medium text-foreground"
                      data-testid="library-page-indicator"
                    >
                      {t("research.library.pageOf", {
                        current: libPage + 1,
                        total: libraryTotalPages,
                      })}
                    </span>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      data-testid="library-page-next"
                      disabled={libPage + 1 >= libraryTotalPages}
                      onClick={() => setLibPage((p) => Math.min(libraryTotalPages - 1, p + 1))}
                    >
                      {t("research.library.nextPage")}
                      <ChevronRight className="size-3.5" />
                    </Button>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      )}

      {/* TAB 3: RESEARCH PROJECTS */}
      {activeTab === "projects" && (
        <div className="space-y-4" data-testid="research-projects-tab">
          {(projectsQuery.error || projectError) && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {projectError ?? errorText(projectsQuery.error)}
            </div>
          )}

          {projectsQuery.isLoading ? (
            <div className="py-10 text-center text-sm text-muted-foreground">
              {t("common.loading")}
            </div>
          ) : (projectsQuery.data ?? []).length === 0 ? (
            <EmptyState
              icon={FolderKanban}
              title={t("research.projects.empty")}
              description={t("research.projects.emptyDesc")}
              action={
                <Button type="button" size="sm" onClick={openCreateProjectModal}>
                  <Plus className="size-4" />
                  {t("research.projects.create")}
                </Button>
              }
            />
          ) : (
            <div className="grid gap-4 md:grid-cols-2" data-testid="research-projects-grid">
              {(projectsQuery.data ?? []).map((proj) => (
                <Card
                  key={proj.id}
                  data-testid={`research-project-card-${proj.id}`}
                  className="transition-colors hover:border-primary/40"
                >
                  <CardHeader className="pb-2">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 space-y-1">
                        <CardTitle
                          className="cursor-pointer truncate text-base hover:text-primary"
                          onClick={() => navigate(`/research/${proj.id}`)}
                        >
                          {proj.title}
                        </CardTitle>
                        {proj.field && (
                          <CardDescription className="text-xs">{proj.field}</CardDescription>
                        )}
                      </div>
                      <Badge className="bg-muted text-[10px]">
                        {t(`research.projects.statuses.${proj.status}`)}
                      </Badge>
                    </div>
                  </CardHeader>
                  <CardContent className="space-y-3 text-xs">
                    {proj.description && (
                      <p className="line-clamp-2 leading-5 text-muted-foreground">
                        {proj.description}
                      </p>
                    )}

                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge className="border-primary/30 bg-primary/10 text-primary">
                        {t("research.projects.paperProgress", {
                          finished: proj.finishedCount,
                          total: proj.paperCount,
                        })}
                      </Badge>
                      {proj.tags.map((tag) => (
                        <Badge key={tag} className="bg-muted text-[10px]">
                          #{tag}
                        </Badge>
                      ))}
                    </div>

                    <div className="flex items-center justify-between pt-1">
                      <Link
                        to={`/research/${proj.id}`}
                        data-testid={`open-project-${proj.id}`}
                        className={buttonVariants({ size: "sm" })}
                      >
                        {t("research.projects.openProject")}
                      </Link>
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.edit")}
                          onClick={() => openEditProjectModal(proj)}
                        >
                          <Pencil className="size-3.5" />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.delete")}
                          data-testid={`delete-project-${proj.id}`}
                          onClick={() => setDeleteProjectTarget(proj)}
                        >
                          <Trash2 className="size-3.5 text-destructive" />
                        </Button>
                      </div>
                    </div>
                  </CardContent>
                </Card>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Import Modal */}
      <PaperImportModal
        isOpen={importModalOpen}
        onClose={() => setImportModalOpen(false)}
        onImported={() => {
          setLibPage(0);
          void Promise.all([
            qc.invalidateQueries({ queryKey: ["researchPapers"] }),
            qc.invalidateQueries({ queryKey: ["researchProjects"] }),
            qc.invalidateQueries({ queryKey: ["materials"] }),
            qc.invalidateQueries({ queryKey: ["citationGraph"] }),
          ]);
        }}
      />

      {/* Citation Export Modal */}
      {citationModalOpen && (
        <div
          data-testid="citation-export-modal-backdrop"
          className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget && !savingCitations && !pushingZotero) {
              setCitationModalOpen(false);
              setCitationSavePath(null);
              setCitationSaveError(null);
              setZoteroPushResult(null);
            }
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            data-testid="citation-export-modal"
            className="ks-glass-dense w-full max-w-xl space-y-4 rounded-2xl border border-[var(--ks-glass-border)] p-5 shadow-xl"
          >
            <div className="flex items-center justify-between">
              <div>
                <h2 className="text-base font-semibold">
                  {t("research.library.exportModalTitle")}
                </h2>
                <p className="text-xs text-muted-foreground">
                  {t("research.library.exportModalDesc", {
                    count: selectedPaperIds.length,
                  })}
                </p>
              </div>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("common.close")}
                disabled={savingCitations || pushingZotero}
                onClick={() => {
                  setCitationModalOpen(false);
                  setCitationSavePath(null);
                  setCitationSaveError(null);
                  setZoteroPushResult(null);
                }}
              >
                <X className="size-4" />
              </Button>
            </div>

            <div className="space-y-2">
              <div className="space-y-1">
                <Label className="text-xs">{t("research.library.exportFormatLabel")}</Label>
                <Select
                  data-testid="citation-export-format-select"
                  value={citationFormat}
                  onChange={(e) => {
                    setCitationFormat(e.target.value as CitationExportFormat);
                    setCitationSavePath(null);
                    setCitationSaveError(null);
                  }}
                >
                  {CITATION_FORMATS.map((fmt) => (
                    <option key={fmt} value={fmt}>
                      {t(`research.library.exportFormats.${fmt}`)}
                    </option>
                  ))}
                </Select>
              </div>
              {(citationFormat === "bibtex" || citationFormat === "ris") && (
                <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                  <input
                    type="checkbox"
                    data-testid="citation-export-include-notes"
                    checked={includeCitationNotes}
                    disabled={savingCitations || pushingZotero}
                    onChange={(e) => {
                      setIncludeCitationNotes(e.target.checked);
                      setCitationSavePath(null);
                      setZoteroPushResult(null);
                    }}
                    className="size-3.5 accent-primary"
                  />
                  <span>{t("research.library.includeNotes")}</span>
                </label>
              )}
            </div>

            {zoteroPushResult && (
              <div
                role="status"
                data-testid="citation-export-zotero-status"
                className={cn(
                  "flex flex-wrap items-center justify-between gap-2 rounded-lg border p-2.5 text-xs",
                  zoteroPushResult.connectorReachable
                    ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                    : "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-200",
                )}
              >
                <span>
                  {zoteroPushResult.connectorReachable
                    ? t("research.library.pushZoteroSuccess", {
                        count: zoteroPushResult.pushedCount,
                      })
                    : t("research.library.pushZoteroOffline")}
                </span>
                {!zoteroPushResult.connectorReachable && (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="citation-export-zotero-save-ris-btn"
                    disabled={savingCitations}
                    onClick={() => void handleSaveFallbackRis()}
                  >
                    <Download className="size-3.5" />
                    {t("research.library.saveFallbackRisBtn")}
                  </Button>
                )}
              </div>
            )}

            {(citationSaveError || citationExportQuery.error) && (
              <div
                role="alert"
                data-testid="citation-export-error"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
              >
                {citationSaveError ?? errorText(citationExportQuery.error)}
              </div>
            )}

            {citationSavePath && (
              <div
                role="status"
                data-testid="citation-export-saved"
                className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
              >
                {t("research.library.citationsSaved", { path: citationSavePath })}
              </div>
            )}

            <Textarea
              readOnly
              rows={10}
              data-testid="citation-export-preview"
              value={citationExportQuery.data?.content ?? ""}
              className="font-mono text-xs"
            />

            <div className="flex flex-wrap items-center justify-between gap-2">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                data-testid="citation-export-push-zotero-btn"
                disabled={selectedPaperIds.length === 0 || pushingZotero || savingCitations}
                onClick={() => void handlePushToZotero()}
              >
                {pushingZotero ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <Send className="size-3.5" />
                )}
                {pushingZotero
                  ? t("research.library.pushingZotero")
                  : t("research.library.pushZoteroBtn")}
              </Button>
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="citation-export-copy-btn"
                  disabled={!citationExportQuery.data?.content}
                  onClick={() => void handleCopyCitations()}
                >
                  {copiedCitations ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
                  {copiedCitations
                    ? t("research.library.copiedCitations")
                    : t("research.library.copyCitations")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  data-testid="citation-export-save-btn"
                  disabled={!citationExportQuery.data?.content || savingCitations}
                  onClick={() => void handleSaveCitationsFile()}
                >
                  {savingCitations ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <Download className="size-3.5" />
                  )}
                  {t("research.library.saveCitationsFile")}
                </Button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Project Create / Edit Modal */}
      {projectModal && (
        <div
          data-testid="research-project-modal-backdrop"
          className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget && !upsertProjectMutation.isPending) {
              setProjectModal(null);
            }
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            data-testid="research-project-modal"
            className="ks-glass-dense w-full max-w-md space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-5 shadow-xl"
          >
            <div className="flex items-center justify-between">
              <h2 className="text-base font-semibold">
                {projectModal.mode === "create"
                  ? t("research.projects.create")
                  : t("research.projects.edit")}
              </h2>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("common.close")}
                disabled={upsertProjectMutation.isPending}
                onClick={() => setProjectModal(null)}
              >
                <X className="size-4" />
              </Button>
            </div>

            {projectError && (
              <div
                role="alert"
                data-testid="research-project-modal-error"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
              >
                {projectError}
              </div>
            )}

            <div className="space-y-3 text-sm">
              <div className="space-y-1">
                <Label>{t("research.projects.titleLabel")}</Label>
                <Input
                  data-testid="research-project-title-input"
                  value={projTitle}
                  onChange={(e) => setProjTitle(e.target.value)}
                  placeholder={t("research.projects.titlePlaceholder")}
                />
              </div>
              <div className="space-y-1">
                <Label>{t("research.projects.fieldLabel")}</Label>
                <Input
                  value={projField}
                  onChange={(e) => setProjField(e.target.value)}
                  placeholder={t("research.projects.fieldPlaceholder")}
                />
              </div>
              <div className="space-y-1">
                <Label>{t("research.projects.descLabel")}</Label>
                <Textarea
                  rows={3}
                  value={projDesc}
                  onChange={(e) => setProjDesc(e.target.value)}
                  placeholder={t("research.projects.descPlaceholder")}
                />
              </div>
              <div className="grid grid-cols-2 gap-3">
                <div className="space-y-1">
                  <Label>{t("research.projects.tagsLabel")}</Label>
                  <Input
                    value={projTags}
                    onChange={(e) => setProjTags(e.target.value)}
                    placeholder={t("research.projects.tagsPlaceholder")}
                  />
                </div>
                <div className="space-y-1">
                  <Label>{t("research.projects.statusLabel")}</Label>
                  <Select
                    value={projStatus}
                    onChange={(e) => setProjStatus(e.target.value as ResearchProjectStatus)}
                  >
                    {(["active", "completed", "archived"] as const).map((st) => (
                      <option key={st} value={st}>
                        {t(`research.projects.statuses.${st}`)}
                      </option>
                    ))}
                  </Select>
                </div>
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={upsertProjectMutation.isPending}
                onClick={() => setProjectModal(null)}
              >
                {t("common.cancel")}
              </Button>
              <Button
                type="button"
                size="sm"
                data-testid="research-project-save-btn"
                disabled={!projTitle.trim() || upsertProjectMutation.isPending}
                onClick={() => upsertProjectMutation.mutate()}
              >
                {upsertProjectMutation.isPending ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : null}
                {t("common.save")}
              </Button>
            </div>
          </div>
        </div>
      )}

      {/* Delete Paper Confirm */}
      <ConfirmModal
        isOpen={Boolean(deletePaperTarget)}
        title={t("common.delete")}
        description={
          deletePaperTarget
            ? t("research.library.deleteConfirm", { title: deletePaperTarget.title })
            : ""
        }
        isPending={deletePaperMutation.isPending}
        onCancel={() => setDeletePaperTarget(null)}
        onConfirm={() => {
          if (deletePaperTarget) deletePaperMutation.mutate(deletePaperTarget.id);
        }}
      />

      {/* Delete Project Confirm */}
      <ConfirmModal
        isOpen={Boolean(deleteProjectTarget)}
        title={t("common.delete")}
        description={
          deleteProjectTarget
            ? t("research.projects.deleteConfirm", { title: deleteProjectTarget.title })
            : ""
        }
        isPending={deleteProjectMutation.isPending}
        onCancel={() => setDeleteProjectTarget(null)}
        onConfirm={() => {
          if (deleteProjectTarget) deleteProjectMutation.mutate(deleteProjectTarget.id);
        }}
      />
    </div>
  );
}
