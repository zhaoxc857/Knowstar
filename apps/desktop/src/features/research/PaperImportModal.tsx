import { useCallback, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, FileUp, FolderOpen, Info, Loader2, Plus, Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY } from "@/app/useSettings";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type AcademicProviderId,
  type BatchPaperImportResult,
  type PaperIngestEvent,
  type PaperSearchResponse,
  type PaperSearchResult,
  type PaperView,
} from "@/lib/ipc";
import { invalidateResearchImportMutation } from "@/lib/researchCacheSync";
import { formatPaperByline, sanitizeHttpPaperUrl } from "@/lib/researchFormatters";
import {
  isModKey,
  isResearchImeComposing,
  type ResearchKeyEventLike,
} from "@/lib/researchShortcuts";
import { cn } from "@/lib/utils";

type ImportTab = "identifier" | "search" | "bib" | "zotero" | "localPdf";

const ALL_IMPORT_PROVIDERS: readonly AcademicProviderId[] = [
  "arxiv",
  "dblp",
  "openalex",
  "semantic_scholar",
  "crossref",
  "pubmed",
  "biorxiv",
] as const;

const DEFAULT_CS_IMPORT_PROVIDERS: readonly AcademicProviderId[] = [
  "arxiv",
  "dblp",
  "openalex",
  "semantic_scholar",
  "crossref",
] as const;

const BIOMED_IMPORT_PROVIDERS: readonly AcademicProviderId[] = ["pubmed", "biorxiv"] as const;

export interface PaperImportModalProps {
  isOpen: boolean;
  onClose: () => void;
  defaultProjectId?: string | null;
  defaultTab?: ImportTab;
  onImported?: (papers: PaperView[]) => void;
}

export function PaperImportModal({
  isOpen,
  onClose,
  defaultProjectId = null,
  defaultTab = "identifier",
  onImported,
}: PaperImportModalProps) {
  if (!isOpen) return null;
  return (
    <PaperImportModalBody
      key={`${defaultProjectId ?? ""}:${defaultTab}`}
      onClose={onClose}
      defaultProjectId={defaultProjectId}
      defaultTab={defaultTab}
      onImported={onImported}
    />
  );
}

function PaperImportModalBody({
  onClose,
  defaultProjectId = null,
  defaultTab = "identifier",
  onImported,
}: Omit<PaperImportModalProps, "isOpen">) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const bibFileRef = useRef<HTMLInputElement | null>(null);

  const [tab, setTab] = useState<ImportTab>(defaultTab);
  const [targetProjectId, setTargetProjectId] = useState<string>(defaultProjectId ?? "");
  const [identifier, setIdentifier] = useState("");
  const [downloadPdf, setDownloadPdf] = useState(true);

  const [searchQuery, setSearchQuery] = useState("");
  const [searchProviders, setSearchProviders] = useState<AcademicProviderId[]>([
    ...DEFAULT_CS_IMPORT_PROVIDERS,
  ]);
  const [searchYearFrom, setSearchYearFrom] = useState("");
  const [searchYearTo, setSearchYearTo] = useState("");
  const [searchResponse, setSearchResponse] = useState<PaperSearchResponse | null>(null);
  const [importingExternalId, setImportingExternalId] = useState<string | null>(null);

  const [bibContent, setBibContent] = useState("");
  const [bibFormatHint, setBibFormatHint] = useState<"auto" | "bibtex" | "ris">("auto");
  const [bibImportPdfs, setBibImportPdfs] = useState(false);
  const [bibBaseDir, setBibBaseDir] = useState("");

  const [zoteroDir, setZoteroDir] = useState("");
  const [zoteroDirTouched, setZoteroDirTouched] = useState(false);
  const [zoteroCollection, setZoteroCollection] = useState("");
  const [zoteroCollectionId, setZoteroCollectionId] = useState<number | null>(null);
  const [zoteroImportPdfs, setZoteroImportPdfs] = useState(true);
  const [zoteroImportNotes, setZoteroImportNotes] = useState(true);

  const [localPdfPath, setLocalPdfPath] = useState("");

  const [busy, setBusy] = useState(false);
  const submittingRef = useRef(false);
  const [ingestEvent, setIngestEvent] = useState<PaperIngestEvent | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [batchResult, setBatchResult] = useState<BatchPaperImportResult | null>(null);
  const [singlePaperResult, setSinglePaperResult] = useState<PaperView | null>(null);

  const projectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
  });

  const zoteroInspectQuery = useQuery({
    queryKey: ["researchZoteroInspect", zoteroDirTouched ? zoteroDir.trim() : ""],
    queryFn: async () => {
      const trimmed = zoteroDirTouched ? zoteroDir.trim() : "";
      try {
        return (await api.researchZoteroInspect(trimmed || null)) ?? null;
      } catch {
        if (trimmed) {
          return {
            detectedDir: null,
            activeDir: trimmed,
            valid: false,
            collections: [],
          };
        }
        return null;
      }
    },
    enabled: tab === "zotero",
    staleTime: 10_000,
    retry: false,
  });

  const effectiveZoteroDir = zoteroDirTouched
    ? zoteroDir
    : zoteroDir ||
      zoteroInspectQuery.data?.activeDir ||
      zoteroInspectQuery.data?.detectedDir ||
      "";
  const zoteroCollections = zoteroInspectQuery.data?.collections ?? [];

  const persistZoteroDirSetting = useCallback(
    async (dirPath: string) => {
      const trimmed = dirPath.trim();
      if (!trimmed) return;
      try {
        const current = await api.settingsGet();
        if (current && (current.zoteroDataDir ?? null) !== trimmed) {
          const next = { ...current, zoteroDataDir: trimmed };
          await api.settingsSet(next);
          qc.setQueryData(SETTINGS_KEY, next);
        }
      } catch {
        // Ignore outside configured settings context (e.g. partial mocks)
      }
    },
    [qc],
  );

  const projectIdOrNull = targetProjectId.trim() || null;

  const invalidateResearch = useCallback(async () => {
    await invalidateResearchImportMutation(qc, {
      projectId: projectIdOrNull,
      includeMaterials: true,
      includeNotes: true,
    });
  }, [projectIdOrNull, qc]);

  const toggleSearchProvider = (provider: AcademicProviderId) => {
    setSearchProviders((prev) =>
      prev.includes(provider) ? prev.filter((p) => p !== provider) : [...prev, provider],
    );
  };

  const importBiomedEnabled = BIOMED_IMPORT_PROVIDERS.every((p) => searchProviders.includes(p));

  const toggleImportBiomedProviders = () => {
    setSearchProviders((prev) => {
      if (BIOMED_IMPORT_PROVIDERS.every((p) => prev.includes(p))) {
        return prev.filter((p) => !BIOMED_IMPORT_PROVIDERS.includes(p));
      }
      return Array.from(new Set([...prev, ...BIOMED_IMPORT_PROVIDERS]));
    });
  };

  const handleSearchProvidersSubmit = useCallback(async () => {
    const trimmed = searchQuery.trim();
    if (!trimmed || busy || submittingRef.current) return;
    submittingRef.current = true;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    try {
      const res = await api.researchPaperSearch({
        query: trimmed,
        providers: searchProviders.length > 0 ? searchProviders : null,
        yearFrom: searchYearFrom.trim()
          ? Number.parseInt(searchYearFrom.trim(), 10) || null
          : null,
        yearTo: searchYearTo.trim() ? Number.parseInt(searchYearTo.trim(), 10) || null : null,
        limit: 10,
      });
      setSearchResponse(res);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }, [busy, errorText, searchProviders, searchQuery, searchYearFrom, searchYearTo]);

  const handleImportSearchHit = async (item: PaperSearchResult) => {
    if (busy || importingExternalId) return;
    setImportingExternalId(item.externalId);
    setErrorMsg(null);
    setSinglePaperResult(null);
    try {
      const paper = await api.researchPaperCreate({
        projectId: projectIdOrNull,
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
      });
      setSinglePaperResult(paper);
      setSearchResponse((prev) =>
        prev
          ? {
              ...prev,
              results: prev.results.map((r) =>
                r.externalId === item.externalId && r.sourceProvider === item.sourceProvider
                  ? { ...r, inLibraryPaperId: paper.id }
                  : r,
              ),
            }
          : prev,
      );
      await invalidateResearch();
      onImported?.([paper]);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      setImportingExternalId(null);
    }
  };

  const handleIdentifierSubmit = useCallback(async () => {
    const trimmed = identifier.trim();
    if (!trimmed || busy || submittingRef.current) return;
    submittingRef.current = true;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    setIngestEvent(null);
    try {
      const paper = await api.researchPaperImportByIdentifier(
        {
          identifier: trimmed,
          projectId: projectIdOrNull,
          downloadPdf,
        },
        (ev) => setIngestEvent(ev),
      );
      setSinglePaperResult(paper);
      setIdentifier("");
      await invalidateResearch();
      onImported?.([paper]);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }, [busy, downloadPdf, errorText, identifier, invalidateResearch, onImported, projectIdOrNull]);

  const handleBibSubmit = useCallback(async () => {
    if (!bibContent.trim() || busy || submittingRef.current) return;
    submittingRef.current = true;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    try {
      const res = await api.researchPaperImportBib({
        content: bibContent,
        formatHint: bibFormatHint,
        projectId: projectIdOrNull,
        importAttachedPdfs: bibImportPdfs,
        baseDir: bibBaseDir.trim() || null,
      });
      setBatchResult(res);
      await invalidateResearch();
      onImported?.(res.papers);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }, [
    bibBaseDir,
    bibContent,
    bibFormatHint,
    bibImportPdfs,
    busy,
    errorText,
    invalidateResearch,
    onImported,
    projectIdOrNull,
  ]);

  const handleZoteroSubmit = useCallback(async () => {
    const targetDir = effectiveZoteroDir.trim();
    if (!targetDir || busy || submittingRef.current) return;
    submittingRef.current = true;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    try {
      const res = await api.researchZoteroScanImport({
        zoteroDir: targetDir,
        projectId: projectIdOrNull,
        importPdfs: zoteroImportPdfs,
        collectionName: zoteroCollection.trim() || null,
        ...(zoteroCollectionId !== null ? { collectionId: zoteroCollectionId } : {}),
        importNotes: zoteroImportNotes,
      });
      setBatchResult(res);
      void persistZoteroDirSetting(targetDir);
      await invalidateResearch();
      onImported?.(res.papers);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }, [
    busy,
    effectiveZoteroDir,
    errorText,
    invalidateResearch,
    onImported,
    persistZoteroDirSetting,
    projectIdOrNull,
    zoteroCollection,
    zoteroCollectionId,
    zoteroImportNotes,
    zoteroImportPdfs,
  ]);

  const handleLocalPdfSubmit = useCallback(async () => {
    if (!localPdfPath.trim() || busy || submittingRef.current) return;
    submittingRef.current = true;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    setIngestEvent(null);
    try {
      const paper = await api.researchPaperImportLocalPdf(
        {
          path: localPdfPath.trim(),
          projectId: projectIdOrNull,
        },
        (ev) => setIngestEvent(ev),
      );
      setSinglePaperResult(paper);
      setLocalPdfPath("");
      await invalidateResearch();
      onImported?.([paper]);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }, [busy, errorText, invalidateResearch, localPdfPath, onImported, projectIdOrNull]);

  const dispatchActiveTabQuickSubmit = useCallback(
    (e: ResearchKeyEventLike & { preventDefault: () => void }): boolean => {
      if (e.defaultPrevented || isResearchImeComposing(e)) return false;
      if (!isModKey(e) || e.key !== "Enter") return false;
      if (busy || Boolean(importingExternalId) || submittingRef.current) return false;

      if (tab === "identifier" && identifier.trim()) {
        e.preventDefault();
        void handleIdentifierSubmit();
        return true;
      }
      if (tab === "search" && searchQuery.trim()) {
        e.preventDefault();
        void handleSearchProvidersSubmit();
        return true;
      }
      if (tab === "bib" && bibContent.trim()) {
        e.preventDefault();
        void handleBibSubmit();
        return true;
      }
      if (tab === "zotero" && effectiveZoteroDir.trim()) {
        e.preventDefault();
        void handleZoteroSubmit();
        return true;
      }
      if (tab === "localPdf" && localPdfPath.trim()) {
        e.preventDefault();
        void handleLocalPdfSubmit();
        return true;
      }
      return false;
    },
    [
      bibContent,
      busy,
      effectiveZoteroDir,
      handleBibSubmit,
      handleIdentifierSubmit,
      handleLocalPdfSubmit,
      handleSearchProvidersSubmit,
      handleZoteroSubmit,
      identifier,
      importingExternalId,
      localPdfPath,
      searchQuery,
      tab,
    ],
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === "Escape" && !busy) {
        onClose();
        return;
      }
      dispatchActiveTabQuickSubmit(e);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [busy, dispatchActiveTabQuickSubmit, onClose]);

  const pickDirectory = async (setter: (dir: string) => void) => {
    try {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked === "string" && picked.trim()) {
        setter(picked.trim());
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const pickLocalPdf = async () => {
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: "PDF", extensions: ["pdf"] }],
      });
      if (typeof picked === "string" && picked.trim()) {
        setLocalPdfPath(picked.trim());
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const renderProgressText = (ev: PaperIngestEvent | null) => {
    if (!ev) return null;
    if (ev.type === "downloading") {
      if (ev.totalBytes && ev.totalBytes > 0) {
        const pct = Math.min(100, Math.round((ev.bytesReceived / ev.totalBytes) * 100));
        return t("research.search.downloadingProgress", { pct });
      }
      return t("research.search.downloadingBytes", {
        kb: Math.max(1, Math.round(ev.bytesReceived / 1024)),
      });
    }
    if (ev.type === "importing") {
      return t("research.search.importingStage", {
        stage: ev.stage,
        done: ev.done,
        total: ev.total,
      });
    }
    return null;
  };

  const progressText = renderProgressText(ingestEvent);

  return (
    <div
      data-testid="paper-import-modal-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !busy) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="paper-import-modal"
        onKeyDown={(e) => {
          dispatchActiveTabQuickSubmit(e);
        }}
        className="ks-glass-dense flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-[var(--ks-glass-border)] shadow-xl"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <h2 className="text-base font-semibold">{t("research.importModal.title")}</h2>
          <div className="flex items-center gap-2">
            <span
              data-testid="paper-import-shortcut-hint"
              className="hidden text-[11px] text-muted-foreground sm:inline"
            >
              {t("researchFlow.shortcuts.importSubmitHint")}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("common.close")}
              disabled={busy}
              onClick={onClose}
            >
              <X className="size-4" />
            </Button>
          </div>
        </div>

        <div className="space-y-4 overflow-y-auto p-5 text-sm">
          {/* Target Project */}
          <div className="space-y-1">
            <Label>{t("research.importModal.targetProject")}</Label>
            <Select
              data-testid="paper-import-project-select"
              value={targetProjectId}
              onChange={(e) => setTargetProjectId(e.target.value)}
            >
              <option value="">{t("research.importModal.noProject")}</option>
              {(projectsQuery.data ?? []).map((proj) => (
                <option key={proj.id} value={proj.id}>
                  {proj.title}
                </option>
              ))}
            </Select>
          </div>

          {/* Tab Strip */}
          <div
            role="tablist"
            className="grid grid-cols-5 rounded-lg border border-border bg-muted/40 p-1 text-xs"
          >
            {(["identifier", "search", "bib", "zotero", "localPdf"] as const).map((key) => (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={tab === key}
                data-testid={`paper-import-tab-${key}`}
                onClick={() => {
                  setTab(key);
                  setErrorMsg(null);
                  setBatchResult(null);
                  setSinglePaperResult(null);
                }}
                className={cn(
                  "rounded-lg px-2 py-1.5 font-medium transition-colors",
                  tab === key
                    ? "ks-glass-pill text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {key === "search"
                  ? t("p2Providers.importModal.tabSearch")
                  : t(`research.importModal.tabs.${key}`)}
              </button>
            ))}
          </div>

          {/* Search Providers Tab */}
          {tab === "search" && (
            <div className="space-y-3" data-testid="paper-import-search-pane">
              <div className="flex flex-wrap gap-2">
                <Input
                  data-testid="paper-import-search-input"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (!isModKey(e) && !isResearchImeComposing(e) && e.key === "Enter") {
                      e.preventDefault();
                      void handleSearchProvidersSubmit();
                    }
                  }}
                  placeholder={t("p2Providers.importModal.queryPlaceholder")}
                  className="min-w-[200px] flex-1"
                />
                <Input
                  type="number"
                  data-testid="paper-import-search-year-from"
                  value={searchYearFrom}
                  onChange={(e) => setSearchYearFrom(e.target.value)}
                  placeholder={t("research.search.yearFrom")}
                  className="w-24 text-xs"
                />
                <Input
                  type="number"
                  data-testid="paper-import-search-year-to"
                  value={searchYearTo}
                  onChange={(e) => setSearchYearTo(e.target.value)}
                  placeholder={t("research.search.yearTo")}
                  className="w-24 text-xs"
                />
                <Button
                  type="button"
                  data-testid="paper-import-search-submit"
                  title={t("researchFlow.shortcuts.importSubmitHint")}
                  disabled={!searchQuery.trim() || busy}
                  onClick={() => void handleSearchProvidersSubmit()}
                >
                  {busy ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <Search className="size-4" />
                  )}
                  {busy
                    ? t("p2Providers.importModal.searching")
                    : t("p2Providers.importModal.searchBtn")}
                  {!busy && (
                    <kbd
                      data-testid="paper-import-shortcut-kbd"
                      className="ml-1 rounded border border-current/25 bg-background/20 px-1 py-0.5 font-mono text-[10px] leading-none opacity-85"
                    >
                      {t("researchFlow.shortcuts.importKeyBadge")}
                    </kbd>
                  )}
                </Button>
              </div>

              <div className="flex flex-wrap items-center gap-1.5 text-xs">
                <span className="text-muted-foreground">{t("research.search.providersLabel")}:</span>
                {ALL_IMPORT_PROVIDERS.map((prov) => {
                  const checked = searchProviders.includes(prov);
                  return (
                    <label
                      key={prov}
                      className={cn(
                        "inline-flex cursor-pointer items-center gap-1 rounded-full border px-2 py-0.5 transition-colors",
                        checked
                          ? "border-primary/50 bg-primary/10 font-medium text-primary"
                          : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:bg-accent/40 hover:text-foreground",
                      )}
                    >
                      <input
                        type="checkbox"
                        data-testid={`paper-import-provider-${prov}`}
                        checked={checked}
                        onChange={() => toggleSearchProvider(prov)}
                        className="size-3 accent-primary"
                      />
                      <span>{t(`p2Providers.names.${prov}`)}</span>
                    </label>
                  );
                })}
                <button
                  type="button"
                  data-testid="paper-import-preset-biomed"
                  onClick={toggleImportBiomedProviders}
                  className={cn(
                    "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                    importBiomedEnabled
                      ? "border-emerald-500/50 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                      : "border-border bg-muted/40 text-muted-foreground hover:bg-accent hover:text-foreground",
                  )}
                >
                  {importBiomedEnabled
                    ? t("p2Providers.presets.biomedActive")
                    : t("p2Providers.presets.toggleBiomed")}
                </button>
              </div>

              {searchResponse && searchResponse.providerStatuses.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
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
                <p className="rounded-lg border border-dashed border-border p-3 text-xs text-muted-foreground">
                  {t("p2Providers.importModal.idleHint")}
                </p>
              ) : searchResponse.results.length === 0 ? (
                <p className="rounded-lg border border-dashed border-border p-3 text-xs text-muted-foreground">
                  {t("p2Providers.importModal.emptyHint")}
                </p>
              ) : (
                <div
                  className="max-h-64 space-y-2 overflow-y-auto pr-1"
                  data-testid="paper-import-search-results"
                >
                  {searchResponse.results.map((item) => {
                    const isImporting = importingExternalId === item.externalId;
                    return (
                      <div
                        key={`${item.sourceProvider}:${item.externalId}`}
                        data-testid={`paper-import-hit-${item.externalId}`}
                        className="ks-glass-surface flex items-start justify-between gap-2 rounded-xl border border-[var(--ks-glass-border)] p-2.5 text-xs"
                      >
                        <div className="min-w-0 space-y-1">
                          <div className="font-medium leading-snug text-foreground">
                            {item.title}
                          </div>
                          <div className="text-[11px] text-muted-foreground">
                            {formatPaperByline(
                              {
                                authors: item.authors,
                                venue: item.venue,
                                year: item.year,
                              },
                              3,
                            )}
                          </div>
                          <div className="flex flex-wrap items-center gap-1">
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
                          </div>
                        </div>
                        <div className="shrink-0">
                          {item.inLibraryPaperId ? (
                            <Badge className="border-primary/30 bg-primary/10 text-[11px] text-primary">
                              {t("p2Providers.importModal.importedBadge")}
                            </Badge>
                          ) : (
                            <Button
                              type="button"
                              size="sm"
                              variant="outline"
                              data-testid={`paper-import-hit-btn-${item.externalId}`}
                              disabled={busy || Boolean(importingExternalId)}
                              onClick={() => void handleImportSearchHit(item)}
                            >
                              {isImporting ? (
                                <Loader2 className="size-3.5 animate-spin" />
                              ) : (
                                <Plus className="size-3.5" />
                              )}
                              {t("p2Providers.importModal.importBtn")}
                            </Button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {/* Identifier Tab */}
          {tab === "identifier" && (
            <div className="space-y-3" data-testid="paper-import-identifier-pane">
              <div className="space-y-1">
                <Label>{t("research.importModal.identifierLabel")}</Label>
                <Input
                  data-testid="paper-import-identifier-input"
                  value={identifier}
                  onChange={(e) => setIdentifier(e.target.value)}
                  placeholder={t("research.importModal.identifierPlaceholder")}
                />
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={downloadPdf}
                  onChange={(e) => setDownloadPdf(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.downloadOaPdf")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-identifier-submit"
                  title={t("researchFlow.shortcuts.importSubmitHint")}
                  disabled={!identifier.trim() || busy}
                  onClick={() => void handleIdentifierSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy ? t("research.importModal.importing") : t("research.importModal.identifierSubmit")}
                  {!busy && (
                    <kbd
                      data-testid="paper-import-shortcut-kbd"
                      className="ml-1 rounded border border-current/25 bg-background/20 px-1 py-0.5 font-mono text-[10px] leading-none opacity-85"
                    >
                      {t("researchFlow.shortcuts.importKeyBadge")}
                    </kbd>
                  )}
                </Button>
              </div>
            </div>
          )}

          {/* BibTeX / RIS Tab */}
          {tab === "bib" && (
            <div className="space-y-3" data-testid="paper-import-bib-pane">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label>{t("research.importModal.bibContentLabel")}</Label>
                <div className="flex items-center gap-2">
                  <input
                    ref={bibFileRef}
                    type="file"
                    accept=".bib,.ris,.txt"
                    className="hidden"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      e.target.value = "";
                      if (!file) return;
                      void file
                        .text()
                        .then((txt) => setBibContent(txt))
                        .catch((err) => setErrorMsg(errorText(err)));
                    }}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid="paper-import-bib-file-btn"
                    onClick={() => bibFileRef.current?.click()}
                  >
                    <FileUp className="size-3.5" />
                    {t("research.importModal.bibFileBtn")}
                  </Button>
                </div>
              </div>
              <Textarea
                rows={6}
                data-testid="paper-import-bib-textarea"
                value={bibContent}
                onChange={(e) => setBibContent(e.target.value)}
                placeholder={t("research.importModal.bibPlaceholder")}
                className="font-mono text-xs"
              />
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label className="text-xs">{t("research.importModal.bibFormatHint")}</Label>
                  <Select
                    value={bibFormatHint}
                    onChange={(e) =>
                      setBibFormatHint(e.target.value as "auto" | "bibtex" | "ris")
                    }
                    className="h-8 text-xs"
                  >
                    <option value="auto">{t("research.importModal.bibFormats.auto")}</option>
                    <option value="bibtex">{t("research.importModal.bibFormats.bibtex")}</option>
                    <option value="ris">{t("research.importModal.bibFormats.ris")}</option>
                  </Select>
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("research.importModal.bibBaseDir")}</Label>
                  <div className="flex gap-1.5">
                    <Input
                      value={bibBaseDir}
                      onChange={(e) => setBibBaseDir(e.target.value)}
                      placeholder={t("research.importModal.bibBaseDirPlaceholder")}
                      className="h-8 text-xs"
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => void pickDirectory(setBibBaseDir)}
                      className="h-8 shrink-0 px-2"
                    >
                      <FolderOpen className="size-3.5" />
                    </Button>
                  </div>
                </div>
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={bibImportPdfs}
                  onChange={(e) => setBibImportPdfs(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.bibImportPdfs")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-bib-submit"
                  title={t("researchFlow.shortcuts.importSubmitHint")}
                  disabled={!bibContent.trim() || busy}
                  onClick={() => void handleBibSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy ? t("research.importModal.importing") : t("research.importModal.bibSubmit")}
                  {!busy && (
                    <kbd
                      data-testid="paper-import-shortcut-kbd"
                      className="ml-1 rounded border border-current/25 bg-background/20 px-1 py-0.5 font-mono text-[10px] leading-none opacity-85"
                    >
                      {t("researchFlow.shortcuts.importKeyBadge")}
                    </kbd>
                  )}
                </Button>
              </div>
            </div>
          )}

          {/* Zotero Tab */}
          {tab === "zotero" && (
            <div className="space-y-3" data-testid="paper-import-zotero-pane">
              <div className="flex items-start gap-2 rounded-lg border border-sky-500/30 bg-sky-500/10 p-2.5 text-xs text-sky-900 dark:text-sky-200">
                <Info className="mt-0.5 size-3.5 shrink-0" />
                <span>{t("research.importModal.zoteroNotice")}</span>
              </div>
              <div className="space-y-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <Label>{t("research.importModal.zoteroDirLabel")}</Label>
                  {zoteroInspectQuery.data?.valid && (
                    <Badge
                      data-testid="paper-import-zotero-detected"
                      className="border-emerald-500/40 bg-emerald-500/10 text-[11px] text-emerald-700 dark:text-emerald-300"
                    >
                      {t("research.importModal.zoteroDetectedBadge")}
                    </Badge>
                  )}
                </div>
                <div className="flex gap-2">
                  <Input
                    data-testid="paper-import-zotero-dir-input"
                    value={effectiveZoteroDir}
                    onChange={(e) => {
                      setZoteroDirTouched(true);
                      setZoteroDir(e.target.value);
                      setZoteroCollectionId(null);
                    }}
                    placeholder={t("research.importModal.zoteroDirPlaceholder")}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() =>
                      void pickDirectory((dir) => {
                        setZoteroDirTouched(true);
                        setZoteroDir(dir);
                        setZoteroCollectionId(null);
                        void persistZoteroDirSetting(dir);
                      })
                    }
                  >
                    <FolderOpen className="size-4" />
                    {t("research.importModal.chooseDir")}
                  </Button>
                </div>
                {effectiveZoteroDir.trim() &&
                  zoteroInspectQuery.data &&
                  !zoteroInspectQuery.data.valid && (
                    <p
                      data-testid="paper-import-zotero-invalid"
                      className="text-xs text-amber-700 dark:text-amber-300"
                    >
                      {t("research.importModal.zoteroInvalidHint")}
                    </p>
                  )}
              </div>
              {zoteroCollections.length > 0 && (
                <div className="space-y-1">
                  <Label>{t("research.importModal.zoteroCollectionSelectLabel")}</Label>
                  <Select
                    data-testid="paper-import-zotero-collection-select"
                    value={zoteroCollectionId !== null ? String(zoteroCollectionId) : ""}
                    onChange={(e) => {
                      const raw = e.target.value;
                      setZoteroCollectionId(raw ? Number.parseInt(raw, 10) : null);
                    }}
                  >
                    <option value="">{t("research.importModal.zoteroAllCollections")}</option>
                    {zoteroCollections.map((col) => (
                      <option key={col.id} value={String(col.id)}>
                        {t("research.importModal.zoteroCollectionCount", {
                          path: col.fullPath,
                          count: col.itemCount,
                        })}
                      </option>
                    ))}
                  </Select>
                </div>
              )}
              <div className="space-y-1">
                <Label>{t("research.importModal.zoteroCollection")}</Label>
                <Input
                  value={zoteroCollection}
                  onChange={(e) => setZoteroCollection(e.target.value)}
                  placeholder={t("research.importModal.zoteroCollectionPlaceholder")}
                />
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={zoteroImportPdfs}
                  onChange={(e) => setZoteroImportPdfs(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.zoteroImportPdfs")}</span>
              </label>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  data-testid="paper-import-zotero-import-notes"
                  checked={zoteroImportNotes}
                  onChange={(e) => setZoteroImportNotes(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.zoteroImportNotes")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-zotero-submit"
                  title={t("researchFlow.shortcuts.importSubmitHint")}
                  disabled={!effectiveZoteroDir.trim() || busy}
                  onClick={() => void handleZoteroSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy
                    ? t("research.importModal.importing")
                    : t("research.importModal.zoteroSubmit")}
                  {!busy && (
                    <kbd
                      data-testid="paper-import-shortcut-kbd"
                      className="ml-1 rounded border border-current/25 bg-background/20 px-1 py-0.5 font-mono text-[10px] leading-none opacity-85"
                    >
                      {t("researchFlow.shortcuts.importKeyBadge")}
                    </kbd>
                  )}
                </Button>
              </div>
            </div>
          )}

          {/* Local PDF Tab */}
          {tab === "localPdf" && (
            <div className="space-y-3" data-testid="paper-import-local-pdf-pane">
              <div className="space-y-1">
                <Label>{t("research.importModal.localPdfLabel")}</Label>
                <div className="flex gap-2">
                  <Input
                    data-testid="paper-import-local-pdf-input"
                    value={localPdfPath}
                    onChange={(e) => setLocalPdfPath(e.target.value)}
                    placeholder={t("research.importModal.localPdfPlaceholder")}
                  />
                  <Button type="button" variant="outline" onClick={() => void pickLocalPdf()}>
                    <FileUp className="size-4" />
                    {t("research.importModal.choosePdf")}
                  </Button>
                </div>
              </div>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-local-pdf-submit"
                  title={t("researchFlow.shortcuts.importSubmitHint")}
                  disabled={!localPdfPath.trim() || busy}
                  onClick={() => void handleLocalPdfSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy
                    ? t("research.importModal.importing")
                    : t("research.importModal.localPdfSubmit")}
                  {!busy && (
                    <kbd
                      data-testid="paper-import-shortcut-kbd"
                      className="ml-1 rounded border border-current/25 bg-background/20 px-1 py-0.5 font-mono text-[10px] leading-none opacity-85"
                    >
                      {t("researchFlow.shortcuts.importKeyBadge")}
                    </kbd>
                  )}
                </Button>
              </div>
            </div>
          )}

          {/* Progress */}
          {busy && progressText && (
            <div
              data-testid="paper-import-progress"
              className="flex items-center gap-2 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2 text-xs text-primary"
            >
              <Loader2 className="size-3.5 animate-spin" />
              <span>{progressText}</span>
            </div>
          )}

          {/* Error */}
          {errorMsg && (
            <div
              role="alert"
              data-testid="paper-import-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorMsg}
            </div>
          )}

          {/* Single Paper Result */}
          {singlePaperResult && (
            <div
              data-testid="paper-import-single-success"
              className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-800 dark:text-emerald-200"
            >
              <div className="flex min-w-0 items-center gap-2">
                <CheckCircle2 className="size-4 shrink-0" />
                <span className="truncate font-medium">{singlePaperResult.title}</span>
              </div>
              {singlePaperResult.materialId && (
                <Badge className="bg-emerald-500/20 text-emerald-800 dark:text-emerald-200">
                  {t("research.library.hasPdfBadge")}
                </Badge>
              )}
            </div>
          )}

          {/* Batch Result */}
          {batchResult && (
            <div
              data-testid="paper-import-batch-success"
              className="space-y-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-800 dark:text-emerald-200"
            >
              <div className="flex items-center gap-1.5 font-semibold">
                <CheckCircle2 className="size-4 shrink-0" />
                <span>{t("research.importModal.summaryTitle")}</span>
              </div>
              <div>
                {t("research.importModal.summaryStats", {
                  imported: batchResult.importedCount,
                  deduplicated: batchResult.deduplicatedCount,
                  pdfs: batchResult.pdfImportedCount,
                  skipped: batchResult.skippedCount,
                })}
              </div>
              {batchResult.warnings.length > 0 && (
                <div className="ks-glass-surface space-y-1 rounded-lg p-2 text-[11px] text-amber-800 dark:text-amber-300">
                  <div className="font-medium">
                    {t("research.importModal.warningsTitle", {
                      count: batchResult.warnings.length,
                    })}
                  </div>
                  <ul className="max-h-24 list-disc overflow-y-auto pl-4">
                    {batchResult.warnings.map((w, idx) => (
                      <li key={idx}>{w}</li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
