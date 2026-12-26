import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowLeft,
  PanelLeft,
  RefreshCw,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { FlashcardQuickModal } from "@/components/FlashcardQuickModal";
import { ReaderQuickNotes, type AddQuote } from "@/features/quickNotes/ReaderQuickNotes";
import { LegacyFormatBanner, VisionSkippedBanner } from "@/components/MaterialWarnings";
import { SearchPanel } from "@/components/SearchPanel";
import { SelectionActionMenu, type SelectionActionType } from "@/components/SelectionActionMenu";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ImportEvent,
  type MaterialDetail,
  type SearchHit,
  type SectionNode,
} from "@/lib/ipc";
import {
  materialAnnotationsApi,
  type MaterialAnnotation,
  type MaterialAnnotationCreateInput,
  type MaterialAnnotationUpdateInput,
} from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { useTutorDrawerStore, type TutorContext } from "@/stores/tutorDrawerStore";
import { AnnotationsSidebar } from "./AnnotationsSidebar";
import { findDeepestSection, OutlineSidebar } from "./OutlineSidebar";
import { PdfViewer, type PdfHighlightCreatePayload } from "./PdfViewer";
import { SlideViewer } from "./SlideViewer";
import { TextReader } from "./TextReader";
import { PageMarkupProvider } from "./usePageMarkup";

export interface ActiveCitation {
  chunkId: string;
  sectionId: string | null;
  sectionTitle: string;
  pageStart: number;
  pageEnd: number;
  snippet: string;
  bboxJson: string | null;
}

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

function readerTutorContext(
  { material, sections }: MaterialDetail,
  page: number,
  selectionText: string | null = null,
): TutorContext {
  return {
    scopeType: "material",
    scopeId: material.id,
    materialId: material.id,
    page,
    sectionTitle: findDeepestSection(sections, page)?.title ?? null,
    selectionText,
    label: material.title,
  };
}

function buildReaderSelectionPrompt(
  action: Exclude<SelectionActionType, "addFlashcard">,
  selectedText: string,
  lang: string,
): string {
  const isZh = lang.toLowerCase().startsWith("zh");
  switch (action) {
    case "explain":
      return isZh
        ? `请详细解释以下选中内容：\n\n"${selectedText}"`
        : `Please explain the following selection in detail:\n\n"${selectedText}"`;
    case "example":
      return isZh
        ? `请针对以下内容举 1-2 个具体例子帮助理解：\n\n"${selectedText}"`
        : `Please give 1-2 concrete examples for the following selection:\n\n"${selectedText}"`;
    case "quiz":
      return isZh
        ? `请基于以下内容出一道练习题（包含参考答案与解析）：\n\n"${selectedText}"`
        : `Please create a practice question (with answer and explanation) based on:\n\n"${selectedText}"`;
    case "followUp":
      return "";
  }
}

type ReaderPanel = "outline" | "search";
type ReaderLayout = "wide" | "split" | "overlay";

// Reserve room for the document after navigation and the docked tutor take their share.
function readerLayout(width: number): ReaderLayout {
  if (width >= 1024) return "wide";
  return width >= 768 ? "split" : "overlay";
}

export function MaterialReaderPage() {
  const { materialId } = useParams<{ materialId: string }>();
  const host = useRef<HTMLDivElement>(null);
  const [layout, setLayout] = useState<ReaderLayout>("wide");
  const [widePanels, setWidePanels] = useState({ outline: true, search: true });
  const [splitPanel, setSplitPanel] = useState<ReaderPanel | null>("outline");
  const [overlay, setOverlay] = useState<ReaderPanel | null>(null);

  useLayoutEffect(() => {
    const element = host.current;
    if (!element) return;
    const measure = (width: number) => {
      if (!width) return;
      const next = readerLayout(width);
      setLayout(next);
      if (next !== "overlay") setOverlay(null);
    };
    measure(element.clientWidth);
    const observer = new ResizeObserver(([entry]) => {
      if (entry) measure(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!overlay) return;
    const onEscape = (event: KeyboardEvent) => {
      if (event.target instanceof Element && event.target.closest("[data-quick-note-window]")) return;
      if (event.key !== "Escape" || event.defaultPrevented || document.querySelector('[role="dialog"],[data-quick-note-capture]')) return;
      event.preventDefault();
      setOverlay(null);
    };
    window.addEventListener("keydown", onEscape, true);
    return () => window.removeEventListener("keydown", onEscape, true);
  }, [overlay]);

  const visible = (panel: ReaderPanel) =>
    layout === "wide" ? widePanels[panel] : (layout === "split" ? splitPanel : overlay) === panel;
  const setPanel = (panel: ReaderPanel, open: boolean) => {
    if (layout === "wide") setWidePanels((prev) => ({ ...prev, [panel]: open }));
    else if (layout === "split") setSplitPanel(open ? panel : null);
    else setOverlay(open ? panel : null);
  };

  return (
    <div ref={host} className="@container/reader h-full min-w-0">
      <ReaderBody
        key={materialId ?? ""}
        materialId={materialId}
        layout={layout}
        showOutline={visible("outline")}
        onToggleOutline={() => setPanel("outline", !visible("outline"))}
        showSearch={visible("search")}
        onToggleSearch={() => setPanel("search", !visible("search"))}
        onOpenSidebar={() => setPanel("search", true)}
        onDismissOverlay={() => setOverlay(null)}
      />
    </div>
  );
}

interface ReaderBodyProps {
  layout: ReaderLayout;
  onDismissOverlay: () => void;
  materialId: string | undefined;
  showOutline: boolean;
  onToggleOutline: () => void;
  showSearch: boolean;
  onToggleSearch: () => void;
  onOpenSidebar: () => void;
}

function ReaderBody({
  layout,
  onDismissOverlay,
  materialId,
  showOutline,
  onToggleOutline,
  showSearch,
  onToggleSearch,
  onOpenSidebar,
}: ReaderBodyProps) {
  const [searchParams, setSearchParams] = useSearchParams();
  const location = useLocation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const openTutor = useTutorDrawerStore((s) => s.openTutor);
  const setReaderContext = useTutorDrawerStore((s) => s.setReaderContext);
  const readerRegionRef = useRef<HTMLDivElement | null>(null);
  const addQuote = useRef<AddQuote>(null);
  const handleQuote = useCallback<AddQuote>((text, pages) => addQuote.current?.(text, pages), []);
  const [flashcardSeed, setFlashcardSeed] = useState<{ front: string; back: string } | null>(null);
  const [rightTab, setRightTab] = useState<"search" | "annotations">("search");
  const [focusedAnnotationId, setFocusedAnnotationId] = useState<string | null>(null);

  const canGoBack =
    location.key !== "default" ||
    (typeof window !== "undefined" &&
      typeof window.history.state?.idx === "number" &&
      window.history.state.idx > 0);

  const initialParsed = parsePageParam(searchParams.get("page"));
  const chunkIdParam = searchParams.get("chunkId")?.trim() || null;

  const [currentPage, setCurrentPage] = useState(initialParsed.page);
  const [activeSectionId, setActiveSectionId] = useState<string | null>(null);
  const [activeHit, setActiveHit] = useState<SearchHit | null>(null);
  const [missingDismissedFor, setMissingDismissedFor] = useState<string | null>(null);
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

  const syncedChunkRef = useRef<string | null>(null);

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

  // All navigation paths converge on currentPage, including continuous PDF scrolling.
  const detail = detailQuery.data;
  useLayoutEffect(() => {
    if (detail) {
      setReaderContext(readerTutorContext(detail, currentPage));
    } else if (materialId && detailQuery.isLoading) {
      // The title bar is already interactive while the outline is loading.
      setReaderContext({ scopeType: "material", scopeId: materialId, materialId, page: currentPage });
    } else {
      setReaderContext(null);
    }
  }, [currentPage, detail, detailQuery.isLoading, materialId, setReaderContext]);

  useLayoutEffect(() => () => setReaderContext(null), [setReaderContext]);

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: Boolean(detailQuery.data?.material.courseId),
  });

  const annotationsQuery = useQuery({
    queryKey: ["materialAnnotations", materialId],
    queryFn: async () => (await materialAnnotationsApi.list(materialId!)) ?? [],
    enabled: Boolean(materialId),
    retry: false,
  });
  const annotations = useMemo(() => annotationsQuery.data ?? [], [annotationsQuery.data]);

  // The IPC returns the persisted record. Keep the page and sidebar in sync without
  // reloading every stroke in a long document after each pointer-up.
  const patchAnnotations = (change: (items: MaterialAnnotation[]) => MaterialAnnotation[]) => {
    const queryKey = ["materialAnnotations", materialId];
    const refresh = qc.isFetching({ queryKey }) || !qc.getQueryData(queryKey);
    if (refresh) void qc.cancelQueries({ queryKey });
    qc.setQueryData<MaterialAnnotation[]>(queryKey, items => change(items ?? []));
    if (refresh) void qc.invalidateQueries({ queryKey });
  };

  const createAnnotationMutation = useMutation({
    mutationFn: (input: MaterialAnnotationCreateInput) => materialAnnotationsApi.create(input),
    onSuccess: item => patchAnnotations(items =>
      [...items.filter(a => a.id !== item.id), item].sort((a, b) => a.page - b.page),
    ),
  });

  const updateAnnotationMutation = useMutation({
    mutationFn: (input: MaterialAnnotationUpdateInput) => materialAnnotationsApi.update(input),
    onSuccess: item => patchAnnotations(items => items.map(a => a.id === item.id ? item : a)),
  });

  const deleteAnnotationMutation = useMutation({
    mutationFn: (id: string) => materialAnnotationsApi.delete(id),
    onSuccess: (_, id) => patchAnnotations(items => items.filter(item => item.id !== id)),
  });

  const handleToggleBookmark = useCallback(
    async (targetPage: number) => {
      if (!materialId) return;
      const existing = annotations.find(
        (a) => a.kind === "bookmark" && a.page === targetPage,
      );
      if (existing) {
        await deleteAnnotationMutation.mutateAsync(existing.id);
      } else {
        await createAnnotationMutation.mutateAsync({
          materialId,
          page: Math.max(1, targetPage),
          kind: "bookmark",
          color: "amber",
        });
      }
    },
    [annotations, createAnnotationMutation, deleteAnnotationMutation, materialId],
  );

  const handleCreatePdfHighlight = useCallback(
    async (payload: PdfHighlightCreatePayload) => {
      if (!materialId) return;
      const created = await createAnnotationMutation.mutateAsync({
        materialId,
        page: payload.page,
        kind: "highlight",
        color: payload.color,
        quoteText: payload.quoteText,
        noteText: payload.noteText || null,
        rectsJson: payload.rectsJson,
      });
      if (created?.id) {
        setFocusedAnnotationId(created.id);
      }
    },
    [createAnnotationMutation, materialId],
  );

  const handleAnnotationClick = useCallback(
    (ann: MaterialAnnotation) => {
      setFocusedAnnotationId(ann.id);
      setRightTab("annotations");
      onOpenSidebar();
    },
    [onOpenSidebar],
  );

  const handleAnnotationToFlashcard = useCallback(
    (ann: MaterialAnnotation) => {
      const front =
        ann.quoteText.trim() ||
        ann.noteText.trim() ||
        t("reader.annotations.bookmarkTitle", { page: ann.page });
      const back = ann.quoteText.trim() ? ann.noteText.trim() : "";
      onDismissOverlay();
      setFlashcardSeed({ front, back });
    },
    [onDismissOverlay, t],
  );

  const handleAnnotationToTutor = useCallback(
    (ann: MaterialAnnotation) => {
      if (!detail) return;
      onDismissOverlay();
      const excerpt = ann.quoteText.trim() || ann.noteText.trim();
      const draftPrompt = excerpt
        ? buildReaderSelectionPrompt("explain", excerpt, i18n.language)
        : "";
      openTutor(readerTutorContext(detail, ann.page, excerpt || null), { draftPrompt });
    },
    [detail, i18n.language, onDismissOverlay, openTutor],
  );

  const handleBack = () => {
    if (canGoBack) {
      navigate(-1);
      return;
    }
    const courseId = detailQuery.data?.material.courseId;
    if (!courseId) {
      navigate("/", { replace: true });
      return;
    }
    const explicitCourses = coursesQuery.data;
    if (Array.isArray(explicitCourses)) {
      const isExplicit = explicitCourses.some((c) => c.id === courseId);
      navigate(isExplicit ? `/courses/${courseId}` : "/files", { replace: true });
      return;
    }
    navigate(`/courses/${courseId}`, { replace: true });
  };

  const chunkQuery = useQuery({
    queryKey: ["chunk-resolve", chunkIdParam],
    queryFn: async () => (await api.chunksResolve([chunkIdParam!])) ?? [],
    enabled: Boolean(chunkIdParam),
  });

  const rawResolvedChunk = chunkQuery.data?.[0] ?? null;
  const resolvedChunk =
    rawResolvedChunk && rawResolvedChunk.materialId === materialId
      ? rawResolvedChunk
      : null;

  const activeCitation: ActiveCitation | null = useMemo(() => {
    if (activeHit) {
      return {
        chunkId: activeHit.chunkId,
        sectionId: activeHit.sectionId || null,
        sectionTitle: activeHit.sectionTitle,
        pageStart: Math.max(1, activeHit.pageStart),
        pageEnd: Math.max(1, activeHit.pageEnd),
        snippet: activeHit.snippet,
        bboxJson: activeHit.bboxJson,
      };
    }
    if (resolvedChunk) {
      return {
        chunkId: resolvedChunk.chunkId,
        sectionId: resolvedChunk.sectionId || null,
        sectionTitle: resolvedChunk.sectionTitle,
        pageStart: Math.max(1, resolvedChunk.pageStart),
        pageEnd: Math.max(1, resolvedChunk.pageEnd),
        snippet: resolvedChunk.snippet,
        bboxJson: resolvedChunk.bboxJson,
      };
    }
    return null;
  }, [activeHit, resolvedChunk]);

  const showMissingCitationBanner = Boolean(
    chunkIdParam &&
      missingDismissedFor !== chunkIdParam &&
      !activeHit &&
      chunkQuery.isSuccess &&
      !resolvedChunk,
  );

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

  // Sync page/section when `?chunkId=` resolves
  useEffect(() => {
    if (!resolvedChunk || !chunkIdParam) return;
    if (syncedChunkRef.current === chunkIdParam) return;
    syncedChunkRef.current = chunkIdParam;

    const targetPage = Math.max(1, resolvedChunk.pageStart);
    setActiveSectionId(resolvedChunk.sectionId || null);
    setScrollNonce((n) => n + 1);

    if (searchParams.get("page") === null) {
      const safeTarget =
        knownTotalPages !== null && !isPdfWaitingForDoc
          ? Math.min(targetPage, knownTotalPages)
          : targetPage;
      setCurrentPage(safeTarget);
      setSearchParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          next.set("page", String(safeTarget));
          return next;
        },
        { replace: true },
      );
    }
  }, [
    chunkIdParam,
    isPdfWaitingForDoc,
    knownTotalPages,
    resolvedChunk,
    searchParams,
    setSearchParams,
  ]);

  useEffect(() => {
    if (!chunkIdParam) {
      syncedChunkRef.current = null;
    }
  }, [chunkIdParam]);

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
      if (resolvedChunk && syncedChunkRef.current === chunkIdParam) {
        return;
      }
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
  }, [
    chunkIdParam,
    isPdfWaitingForDoc,
    knownTotalPages,
    resolvedChunk,
    searchParams,
    setSearchParams,
  ]);

  const clearCitation = () => {
    setActiveHit(null);
    if (chunkIdParam) {
      setMissingDismissedFor(chunkIdParam);
      setSearchParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          next.delete("chunkId");
          return next;
        },
        { replace: true },
      );
    }
  };

  const jumpToPage = (
    nextPage: number,
    opts?: { sectionId?: string | null; hit?: SearchHit | null },
  ) => {
    const safe =
      knownTotalPages !== null && !isPdfWaitingForDoc
        ? Math.min(Math.max(1, nextPage), knownTotalPages)
        : Math.max(1, nextPage);
    setCurrentPage(safe);
    setActiveSectionId(opts?.sectionId ?? null);
    setActiveHit(opts?.hit ?? null);
    setScrollNonce((n) => n + 1);
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.set("page", String(safe));
        if (opts?.hit) {
          next.set("chunkId", opts.hit.chunkId);
        } else {
          next.delete("chunkId");
        }
        return next;
      },
      { replace: true },
    );
  };

  const handleSelectSection = (section: SectionNode) => {
    onDismissOverlay();
    jumpToPage(Math.max(1, section.pageStart), { sectionId: section.id, hit: null });
  };

  const handleSelectHit = (hit: SearchHit) => {
    onDismissOverlay();
    if (hit.materialId !== materialId) {
      navigate(
        `/reader/${hit.materialId}?page=${Math.max(1, hit.pageStart)}&chunkId=${encodeURIComponent(hit.chunkId)}`,
      );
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

  const handleSelectionAction = useCallback(
    (action: SelectionActionType, selectedText: string) => {
      if (action === "addFlashcard") {
        setFlashcardSeed({ front: selectedText, back: "" });
        return;
      }
      if (!detail) return;
      openTutor(
        readerTutorContext(detail, currentPage, selectedText),
        { draftPrompt: buildReaderSelectionPrompt(action, selectedText, i18n.language) },
      );
    },
    [currentPage, detail, i18n.language, openTutor],
  );

  if (detailQuery.isLoading) {
    return (
      <div className="flex h-full items-center justify-center text-sm text-muted-foreground">
        {t("common.loading")}
      </div>
    );
  }

  if (detailQuery.error || !detail) {
    return (
      <div className="space-y-4 p-8">
        <Button type="button" variant="ghost" size="sm" onClick={handleBack} aria-label={t("reader.back")}>
          <ArrowLeft className="size-4" />
          {t("reader.back")}
        </Button>
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {detailQuery.error ? errorText(detailQuery.error) : t("reader.notFound")}
        </div>
      </div>
    );
  }

  const { material, sections, slideImages, textContent } = detail;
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
    <div className="flex h-full flex-col overflow-hidden" data-testid="material-reader-page" data-layout={layout}>
      <header className="flex shrink-0 items-center justify-between gap-2 border-b border-foreground/8 bg-background/90 px-3 py-1.5 [&_button]:px-2">
        <div className="flex min-w-0 items-center gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={handleBack}
            aria-label={t("reader.back")}
          >
            <ArrowLeft className="size-4" />
            <span className="hidden @min-[800px]/reader:inline">{t("reader.back")}</span>
          </Button>
          <h1 title={material.title} className="truncate text-[15px] font-semibold">{material.title}</h1>
          <span className="hidden shrink-0 items-center gap-1.5 text-xs text-muted-foreground @min-[720px]/reader:inline-flex">
            <span className="uppercase">{material.kind}</span>
            <span aria-hidden>·</span>
            <span>{t("common.pages", { count: totalPages })}</span>
          </span>
        </div>

        <div className="flex shrink-0 items-center gap-1 text-[13px] [&_button]:text-[13px]">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="reader-ask-tutor-btn"
            aria-label={t("tutor.askAction")}
            title={t("tutor.askAction")}
            onClick={() => {
              const selection = window.getSelection();
              const selectedText = selection?.rangeCount && readerRegionRef.current?.contains(selection.getRangeAt(0).commonAncestorContainer)
                ? selection.toString().trim() : null;
              openTutor(readerTutorContext(detail, currentPage, selectedText || activeCitation?.snippet || null));
            }}
          >
            <Sparkles className="size-4 text-primary" />
            <span className="hidden @min-[610px]/reader:inline">{t("tutor.askAction")}</span>
          </Button>
          <Button
            type="button"
            variant={showOutline ? "secondary" : "ghost"}
            size="sm"
            data-testid="reader-toggle-outline"
            aria-label={t("reader.outline")}
            title={t("reader.outline")}
            aria-pressed={showOutline}
            onClick={onToggleOutline}
          >
            <PanelLeft className="size-4" />
            <span className="hidden @min-[840px]/reader:inline">{t("reader.outline")}</span>
          </Button>
          <Button
            type="button"
            variant={showSearch ? "secondary" : "ghost"}
            size="sm"
            data-testid="reader-toggle-search"
            aria-label={t("reader.search")}
            title={t("reader.search")}
            aria-pressed={showSearch}
            onClick={onToggleSearch}
          >
            <Search className="size-4" />
            <span className="hidden @min-[840px]/reader:inline">{t("reader.search")}</span>
          </Button>
          <ReaderQuickNotes
            key={material.id}
            reader={{ materialId: material.id, title: material.title, page: currentPage, pageCount: totalPages,
              slides: material.kind === "pptx" || material.kind === "ppt", jump: jumpToPage }}
            region={readerRegionRef}
            addQuote={addQuote}
            canCapture={material.parseStatus !== "failed" && ((material.kind === "pdf" && !!pdfNumPages && !pdfLoadFailed) || slideImages.length > 0)}
          />
        </div>
      </header>

      {(hasVisionWarning ||
        hasLegacyFormat ||
        hasFailedBanner ||
        isIndexingInProgress ||
        reindexing ||
        reindexError ||
        extraWarnings.length > 0 ||
        activeCitation ||
        showMissingCitationBanner) && (
        <div className="ks-glass-dense max-h-[30%] shrink-0 space-y-2 overflow-y-auto border-b border-border px-4 py-2.5 [overflow-wrap:anywhere]">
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
          {activeCitation && (
            <div
              data-testid="active-citation-banner"
              className="flex items-start justify-between gap-2 rounded-lg border border-primary/40 bg-primary/10 px-3 py-2 text-xs"
            >
              <div className="min-w-0 space-y-0.5">
                <div className="font-medium text-foreground">
                  {t("reader.activeCitation", {
                    start: activeCitation.pageStart,
                    end: activeCitation.pageEnd,
                    title: activeCitation.sectionTitle,
                  })}
                </div>
                {activeCitation.snippet && (
                  <div className="line-clamp-2 text-muted-foreground">
                    {activeCitation.snippet}
                  </div>
                )}
              </div>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={clearCitation}
                className="shrink-0 rounded p-0.5 hover:bg-primary/20"
              >
                <X className="size-3.5" />
              </button>
            </div>
          )}
          {showMissingCitationBanner && (
            <div
              data-testid="missing-citation-banner"
              className="flex items-center justify-between gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs text-amber-900 dark:text-amber-200"
            >
              <span className="flex items-center gap-1.5">
                <AlertTriangle className="size-3.5 shrink-0" />
                {t("reader.citationMissing")}
              </span>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={clearCitation}
                className="shrink-0 rounded p-0.5 hover:bg-amber-500/20"
              >
                <X className="size-3.5" />
              </button>
            </div>
          )}
        </div>
      )}

      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        {layout === "overlay" && (showOutline || showSearch) && (
          <button
            type="button"
            className="absolute inset-0 z-20 bg-black/15"
            aria-label={t("common.close")}
            data-testid="reader-panel-backdrop"
            onClick={onDismissOverlay}
          />
        )}
        {showOutline && (
          <div className={cn(
            "w-56 shrink-0 overflow-hidden @min-[1160px]/reader:w-64",
            layout === "overlay" && "absolute inset-y-0 left-0 z-30 bg-background shadow-lg",
          )}>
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

        <div
          ref={readerRegionRef}
          data-testid="reader-region"
          inert={layout === "overlay" && (showOutline || showSearch)}
          className="@container/document relative min-w-0 flex-1 overflow-hidden"
        >
          <PageMarkupProvider
            materialId={material.id}
            annotations={annotations}
            create={createAnnotationMutation.mutateAsync}
            remove={deleteAnnotationMutation.mutateAsync}
            inspect={handleAnnotationClick}
            openList={() => {
              setRightTab("annotations");
              onOpenSidebar();
            }}
          >
            {material.parseStatus === "failed" ? (
              textContent?.trim() ? (
                <TextReader
                  key={material.id}
                  kind={material.kind}
                  textContent={textContent}
                  sections={sections}
                  currentPage={currentPage}
                  activeSectionId={activeSectionId}
                  activeCitation={activeCitation}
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
                activeCitation={activeCitation}
                annotations={annotations}
                focusedAnnotationId={focusedAnnotationId}
                onPageChange={(p) => jumpToPage(p)}
                onDocumentLoaded={(n) => {
                  setPdfLoadFailed(false);
                  setPdfNumPages(n);
                }}
                onDocumentError={() => setPdfLoadFailed(true)}
                onCreateHighlight={handleCreatePdfHighlight}
                onToggleBookmark={handleToggleBookmark}
                onAnnotationClick={handleAnnotationClick}
              />
            ) : material.kind === "pptx" || (material.kind === "ppt" && slideImages.length > 0) ? (
              <SlideViewer
                key={material.id}
                materialId={material.id}
                slides={slideImages}
                annotations={annotations}
                focusedAnnotationId={focusedAnnotationId}
                page={currentPage}
                activeCitation={activeCitation}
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
                activeCitation={activeCitation}
                scrollNonce={scrollNonce}
                onSelectSection={handleSelectSection}
              />
            )}
          </PageMarkupProvider>
          {annotationsQuery.isError && (
            <div role="alert" className="absolute inset-x-0 bottom-0 z-10 flex justify-center gap-3 border-t bg-background p-2 text-xs">
              <span>{t("reader.markup.loadFailed")}</span>
              <button type="button" className="text-primary-text" onClick={() => void annotationsQuery.refetch()}>
                {t("reader.markup.retry")}
              </button>
            </div>
          )}
          <SelectionActionMenu
            containerRef={readerRegionRef}
            onAddQuote={handleQuote}
            scopeKind="material"
            scopeId={material.id}
            onAction={handleSelectionAction}
          />
          <FlashcardQuickModal
            isOpen={Boolean(flashcardSeed)}
            onClose={() => setFlashcardSeed(null)}
            initialFront={flashcardSeed?.front ?? ""}
            initialBack={flashcardSeed?.back ?? ""}
            courseId={material.courseId}
            materialId={material.id}
          />
        </div>

        {showSearch && (
          <aside className={cn(
            "flex w-72 min-w-0 shrink-0 flex-col overflow-hidden border-l p-3 @min-[1160px]/reader:w-80",
            layout === "overlay"
              ? "absolute inset-y-0 right-0 z-30 max-w-[90%] bg-background shadow-lg"
              : "ks-glass-surface",
          )}>
            <div
              role="tablist"
              data-testid="reader-right-tabs"
              className="mb-3 grid shrink-0 grid-cols-2 gap-1 border-b border-foreground/8 pb-2 text-xs"
            >
              <button
                type="button"
                role="tab"
                aria-selected={rightTab === "search"}
                data-testid="reader-tab-search"
                onClick={() => setRightTab("search")}
                className={cn(
                  "truncate rounded-md px-2 py-1 font-medium transition-colors",
                  rightTab === "search"
                    ? "bg-foreground/8 text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {t("reader.tabs.search")}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={rightTab === "annotations"}
                data-testid="reader-tab-annotations"
                onClick={() => setRightTab("annotations")}
                className={cn(
                  "inline-flex items-center justify-center gap-1 truncate rounded-md px-2 py-1 font-medium transition-colors",
                  rightTab === "annotations"
                    ? "bg-foreground/8 text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <span className="truncate">{t("reader.annotations.tab")}</span>
                {annotations.length > 0 && (
                  <span className="rounded-full bg-primary/15 px-1.5 text-[10px] font-semibold text-primary">
                    {annotations.length}
                  </span>
                )}
              </button>
            </div>
            <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
              {rightTab === "annotations" ? (
                <AnnotationsSidebar
                  materialId={material.id}
                  currentPage={currentPage}
                  annotations={annotations}
                  isLoading={annotationsQuery.isLoading}
                  focusedAnnotationId={focusedAnnotationId}
                  onJumpToPage={(page) => {
                    onDismissOverlay();
                    jumpToPage(page);
                  }}
                  onCreateAnnotation={(input) => createAnnotationMutation.mutateAsync(input)}
                  onUpdateAnnotation={(input) => updateAnnotationMutation.mutateAsync(input)}
                  onDeleteAnnotation={(id) => deleteAnnotationMutation.mutateAsync(id)}
                  onToggleBookmark={handleToggleBookmark}
                  onTurnIntoFlashcard={handleAnnotationToFlashcard}
                  onSendToTutor={handleAnnotationToTutor}
                />
              ) : (
                <SearchPanel
                  materialId={material.id}
                  disabledReason={searchDisabledReason}
                  onSelectHit={handleSelectHit}
                />
              )}
            </div>
          </aside>
        )}
      </div>
    </div>
  );
}
