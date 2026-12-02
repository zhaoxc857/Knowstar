import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, PanelLeft, RefreshCw, Search, X } from "lucide-react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { LegacyFormatBanner, VisionSkippedBanner } from "@/components/MaterialWarnings";
import { SearchPanel } from "@/components/SearchPanel";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type ImportEvent, type SearchHit, type SectionNode } from "@/lib/ipc";
import { OutlineSidebar } from "./OutlineSidebar";
import { PdfViewer } from "./PdfViewer";
import { SlideViewer } from "./SlideViewer";
import { TextReader } from "./TextReader";

const REDUNDANT_VISION_WARNINGS = new Set([
  "disabled",
  "no_vision_model",
  "missing_api_key",
  "vision_failed",
  "vision_skipped",
  "No vision-capable model configured for Main or Vision role; image content may be incomplete",
  "Vision-capable model configured without valid API key; using OCR-only fallback",
]);

const KNOWN_READER_WARNING_KEYS = new Set([
  "converted_from_legacy_doc",
  "converted_from_legacy_ppt",
  "ppt_rendered_via_python_fallback",
  "import_interrupted",
]);

function isVisionFailureWarning(warning: string): boolean {
  const lower = warning.trim().toLowerCase();
  return (
    lower === "vision_failed" ||
    lower.startsWith("vision enrichment failed") ||
    lower.startsWith("failed to read image")
  );
}

function formatReaderWarning(
  raw: string,
  t: ReturnType<typeof useTranslation>["t"],
): string {
  const trimmed = raw.trim();
  if (KNOWN_READER_WARNING_KEYS.has(trimmed)) {
    return t(`reader.warnings.${trimmed}`);
  }
  if (trimmed === "ocr_skipped" || trimmed.startsWith("ocr_skipped:")) {
    const detail = trimmed.slice("ocr_skipped".length).replace(/^:\s*/, "").trim();
    return detail
      ? t("reader.warnings.ocr_skipped", { detail })
      : t("reader.warnings.ocr_skipped_generic");
  }
  return raw;
}

function parsePageParam(raw: string | null): { hasParam: boolean; valid: boolean; page: number } {
  if (raw === null) {
    return { hasParam: false, valid: true, page: 1 };
  }
  const trimmed = raw.trim();
  if (!/^-?\d+$/.test(trimmed)) {
    return { hasParam: true, valid: false, page: 1 };
  }
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isSafeInteger(parsed) || parsed < 1) {
    return { hasParam: true, valid: false, page: 1 };
  }
  return { hasParam: true, valid: true, page: parsed };
}

export function MaterialReaderPage() {
  const { materialId } = useParams<{ materialId: string }>();
  const [showOutline, setShowOutline] = useState(true);
  const [showSearch, setShowSearch] = useState(true);

  return (
    <ReaderBody
      key={materialId ?? ""}
      materialId={materialId}
      showOutline={showOutline}
      onToggleOutline={() => setShowOutline((v) => !v)}
      showSearch={showSearch}
      onToggleSearch={() => setShowSearch((v) => !v)}
    />
  );
}

interface ReaderBodyProps {
  materialId: string | undefined;
  showOutline: boolean;
  onToggleOutline: () => void;
  showSearch: boolean;
  onToggleSearch: () => void;
}

function ReaderBody({
  materialId,
  showOutline,
  onToggleOutline,
  showSearch,
  onToggleSearch,
}: ReaderBodyProps) {
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t } = useTranslation();
  const errorText = useErrorText();

  const initialParsed = parsePageParam(searchParams.get("page"));
  const [currentPage, setCurrentPage] = useState(initialParsed.page);
  const [activeSectionId, setActiveSectionId] = useState<string | null>(null);
  const [activeHit, setActiveHit] = useState<SearchHit | null>(null);
  const [pdfNumPages, setPdfNumPages] = useState<number | null>(null);
  const [pdfLoadFailed, setPdfLoadFailed] = useState(false);
  const [scrollNonce, setScrollNonce] = useState(0);
  const [reindexing, setReindexing] = useState(false);
  const [reindexProgress, setReindexProgress] = useState<{
    stage: string;
    done: number;
    total: number;
  } | null>(null);
  const [reindexError, setReindexError] = useState<string | null>(null);
  const [generatingOutline, setGeneratingOutline] = useState(false);
  const [outlineError, setOutlineError] = useState<string | null>(null);

  const detailQuery = useQuery({
    queryKey: ["material", materialId],
    queryFn: () => api.materialGet(materialId!),
    enabled: Boolean(materialId),
    refetchInterval: (query) => {
      const status = query.state.data?.material.parseStatus;
      if (status && status !== "ready" && status !== "failed") {
        return 2500;
      }
      return false;
    },
  });

  const knownTotalPages = detailQuery.data
    ? Math.max(
        1,
        pdfNumPages ?? detailQuery.data.material.pageCount,
        detailQuery.data.slideImages.length,
      )
    : null;
  const isPdfWaitingForDoc =
    detailQuery.data?.material.kind === "pdf" &&
    detailQuery.data?.material.parseStatus !== "failed" &&
    pdfNumPages === null &&
    !pdfLoadFailed;

  useEffect(() => {
    const rawParam = searchParams.get("page");
    const parsed = parsePageParam(rawParam);

    if (parsed.hasParam && !parsed.valid) {
      setCurrentPage(1);
      if (rawParam !== "1") {
        setSearchParams(
          (prev) => {
            const next = new URLSearchParams(prev);
            next.set("page", "1");
            return next;
          },
          { replace: true },
        );
      }
      return;
    }

    if (!parsed.hasParam) {
      setCurrentPage(1);
      return;
    }

    if (knownTotalPages !== null && !isPdfWaitingForDoc) {
      const clamped = Math.min(Math.max(1, parsed.page), knownTotalPages);
      setCurrentPage(clamped);
      if (rawParam !== String(clamped)) {
        setSearchParams(
          (prev) => {
            const next = new URLSearchParams(prev);
            next.set("page", String(clamped));
            return next;
          },
          { replace: true },
        );
      }
      return;
    }

    setCurrentPage(parsed.page);
  }, [isPdfWaitingForDoc, knownTotalPages, searchParams, setSearchParams]);

  const jumpToPage = (nextPage: number, opts?: { sectionId?: string | null; hit?: SearchHit | null }) => {
    const safe =
      knownTotalPages !== null && !isPdfWaitingForDoc
        ? Math.min(Math.max(1, nextPage), knownTotalPages)
        : Math.max(1, nextPage);
    setCurrentPage(safe);
    setActiveSectionId(opts?.sectionId ?? null);
    setActiveHit(opts?.hit ?? null);
    setScrollNonce((n) => n + 1);
    setSearchParams({ page: String(safe) }, { replace: true });
  };

  const handleSelectSection = (section: SectionNode) => {
    jumpToPage(Math.max(1, section.pageStart), { sectionId: section.id, hit: null });
  };

  const handleSelectHit = (hit: SearchHit) => {
    if (hit.materialId !== materialId) {
      navigate(`/reader/${hit.materialId}?page=${Math.max(1, hit.pageStart)}`);
      return;
    }
    jumpToPage(Math.max(1, hit.pageStart), { sectionId: hit.sectionId || null, hit });
  };

  const handleReindex = async (enableVision = false) => {
    if (!materialId || reindexing) return;
    setReindexing(true);
    setReindexProgress(null);
    setReindexError(null);
    try {
      await api.materialReindex({ id: materialId, enableVision }, (ev: ImportEvent) => {
        if (ev.type === "progress") {
          setReindexProgress({ stage: ev.stage, done: ev.done, total: ev.total });
        } else if (ev.type === "error") {
          setReindexError(errorText({ code: ev.code, message: ev.message }));
        }
      });
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["material", materialId] }),
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["usageSummary"] }),
        qc.invalidateQueries({ queryKey: ["providerBalance"] }),
      ]);
    } catch (err) {
      setReindexError(errorText(err));
    } finally {
      setReindexing(false);
    }
  };

  const handleGenerateOutline = async () => {
    if (!materialId || generatingOutline) return;
    setGeneratingOutline(true);
    setOutlineError(null);
    try {
      await api.materialGenerateOutline(materialId);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["material", materialId] }),
        qc.invalidateQueries({ queryKey: ["usageSummary"] }),
        qc.invalidateQueries({ queryKey: ["providerBalance"] }),
      ]);
    } catch (err) {
      setOutlineError(errorText(err));
    } finally {
      setGeneratingOutline(false);
    }
  };

  if (detailQuery.isLoading) {
    return (
      <div className="flex h-full items-center justify-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (detailQuery.error || !detailQuery.data) {
    return (
      <div className="p-8">
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {detailQuery.error ? errorText(detailQuery.error) : t("reader.notFound")}
        </div>
      </div>
    );
  }

  const { material, sections, slideImages, textContent } = detailQuery.data;
  const totalPages = Math.max(1, pdfNumPages ?? material.pageCount, slideImages.length);

  const hasVisionFailureWarning = material.warnings.some((w) =>
    isVisionFailureWarning(w),
  );
  const visionBannerReason =
    material.visionSkippedReason?.trim() ||
    (hasVisionFailureWarning ? "vision_failed" : "");
  const hasVisionWarning = Boolean(visionBannerReason);
  const hasLegacyFormat =
    material.warnings.some((w) => w.includes("legacy_format_needs_libreoffice")) ||
    ((material.kind === "ppt" || material.kind === "doc") && material.parseStatus === "failed");
  const hasFailedBanner = material.parseStatus === "failed" && !hasLegacyFormat;
  const isIndexingInProgress =
    material.parseStatus !== "ready" && material.parseStatus !== "failed";
  const canShowReindexAction =
    !hasLegacyFormat &&
    (material.parseStatus !== "ready" || (material.parseStatus === "ready" && sections.length === 0));
  const searchDisabledReason =
    material.parseStatus !== "ready" ? t("search.notReady") : null;
  const extraWarnings = Array.from(
    new Set(
      material.warnings
        .filter(
          (w) =>
            !w.includes("legacy_format_needs_libreoffice") &&
            !REDUNDANT_VISION_WARNINGS.has(w.trim()) &&
            !isVisionFailureWarning(w),
        )
        .map((w) => formatReaderWarning(w, t)),
    ),
  );

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="material-reader-page">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-border bg-card px-4 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => navigate(-1)}
            aria-label={t("reader.back")}
          >
            <ArrowLeft className="size-4" />
            {t("reader.back")}
          </Button>
          <h1 className="truncate text-base font-semibold">{material.title}</h1>
          <Badge className="uppercase">{material.kind}</Badge>
          <Badge className="bg-muted">{t("common.pages", { count: totalPages })}</Badge>
        </div>

        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant={showOutline ? "secondary" : "outline"}
            size="sm"
            onClick={onToggleOutline}
          >
            <PanelLeft className="size-4" />
            {t("reader.outline")}
          </Button>
          <Button
            type="button"
            variant={showSearch ? "secondary" : "outline"}
            size="sm"
            onClick={onToggleSearch}
          >
            <Search className="size-4" />
            {t("reader.search")}
          </Button>
        </div>
      </header>

      {(hasVisionWarning ||
        hasLegacyFormat ||
        hasFailedBanner ||
        isIndexingInProgress ||
        reindexing ||
        reindexError ||
        extraWarnings.length > 0 ||
        activeHit) && (
        <div className="space-y-2 border-b border-border bg-background px-4 py-2.5">
          {hasVisionWarning && (
            <VisionSkippedBanner reason={visionBannerReason} />
          )}
          {hasLegacyFormat && <LegacyFormatBanner />}
          {hasFailedBanner && (
            <div
              role="alert"
              data-testid="material-failed-banner"
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-2.5 text-sm text-destructive"
            >
              <span>{t("reader.parseFailedBanner")}</span>
              {canShowReindexAction && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={reindexing}
                  onClick={() => void handleReindex(false)}
                >
                  <RefreshCw className={`size-3.5 ${reindexing ? "animate-spin" : ""}`} />
                  {reindexing ? t("reader.reindexing") : t("reader.reindex")}
                </Button>
              )}
            </div>
          )}
          {isIndexingInProgress && (
            <div
              data-testid="material-indexing-banner"
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-2 text-xs text-amber-900 dark:text-amber-200"
            >
              <span>
                {t("reader.indexingInProgress", {
                  status: t(`import.status.${material.parseStatus}`),
                })}
              </span>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={reindexing}
                onClick={() => void handleReindex(false)}
              >
                <RefreshCw className={`size-3.5 ${reindexing ? "animate-spin" : ""}`} />
                {reindexing ? t("reader.reindexing") : t("reader.reindex")}
              </Button>
            </div>
          )}
          {reindexing && reindexProgress && (
            <div className="rounded-lg border border-primary/30 bg-primary/5 px-3 py-2 text-xs text-muted-foreground">
              {t("import.progress", {
                stage: t(`import.stages.${reindexProgress.stage}`, {
                  defaultValue: reindexProgress.stage,
                }),
                done: reindexProgress.done,
                total: reindexProgress.total,
              })}
            </div>
          )}
          {reindexError && (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
              {reindexError}
            </div>
          )}
          {extraWarnings.length > 0 && (
            <div
              data-testid="extra-warnings-banner"
              className="rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2 text-xs text-muted-foreground"
            >
              <span className="font-medium">{t("reader.warningsTitle")}: </span>
              {extraWarnings.join(" · ")}
            </div>
          )}
          {activeHit && (
            <div
              data-testid="active-citation-banner"
              className="flex items-center justify-between gap-2 rounded-lg border border-primary/40 bg-primary/10 px-3 py-1.5 text-xs"
            >
              <span>
                {t("reader.activeCitation", {
                  start: activeHit.pageStart,
                  end: activeHit.pageEnd,
                  title: activeHit.sectionTitle,
                })}
              </span>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={() => setActiveHit(null)}
                className="rounded p-0.5 hover:bg-primary/20"
              >
                <X className="size-3.5" />
              </button>
            </div>
          )}
        </div>
      )}

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {showOutline && (
          <div className="w-64 shrink-0 overflow-hidden">
            <OutlineSidebar
              sections={sections}
              currentPage={currentPage}
              activeSectionId={activeSectionId}
              onSelectSection={handleSelectSection}
              onGenerateOutline={() => void handleGenerateOutline()}
              generatingOutline={generatingOutline}
              canGenerateOutline={material.parseStatus === "ready"}
              outlineError={outlineError}
            />
          </div>
        )}

        <div className="min-w-0 flex-1 overflow-hidden">
          {material.parseStatus === "failed" ? (
            textContent?.trim() ? (
              <TextReader
                key={material.id}
                kind={material.kind}
                textContent={textContent}
                sections={sections}
                currentPage={currentPage}
                activeSectionId={activeSectionId}
                scrollNonce={scrollNonce}
                onSelectSection={handleSelectSection}
              />
            ) : null
          ) : material.kind === "pdf" ? (
            <PdfViewer
              key={material.id}
              materialId={material.id}
              page={currentPage}
              totalPages={totalPages}
              onPageChange={(p) => jumpToPage(p)}
              onDocumentLoaded={(n) => {
                setPdfLoadFailed(false);
                setPdfNumPages(n);
              }}
              onDocumentError={() => setPdfLoadFailed(true)}
            />
          ) : material.kind === "pptx" || (material.kind === "ppt" && slideImages.length > 0) ? (
            <SlideViewer
              key={material.id}
              materialId={material.id}
              slides={slideImages}
              page={currentPage}
              onPageChange={(p) => jumpToPage(p)}
            />
          ) : (
            <TextReader
              key={material.id}
              kind={material.kind}
              textContent={textContent}
              sections={sections}
              currentPage={currentPage}
              activeSectionId={activeSectionId}
              scrollNonce={scrollNonce}
              onSelectSection={handleSelectSection}
            />
          )}
        </div>

        {showSearch && (
          <aside className="w-80 shrink-0 overflow-hidden border-l border-border bg-card/50 p-3">
            <SearchPanel
              materialId={material.id}
              disabledReason={searchDisabledReason}
              onSelectHit={handleSelectHit}
            />
          </aside>
        )}
      </div>
    </div>
  );
}
