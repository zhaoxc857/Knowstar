import { useCallback, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useStore } from "zustand";
import { importFileName, materialImportQueue } from "@/lib/materialImportQueue";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useQueryClient } from "@tanstack/react-query";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  BookOpen,
  BookOpenCheck,
  CheckCircle2,
  ChevronDown,
  FileUp,
  FolderInput,
  FolderOpen,
  Info,
  ListChecks,
  RefreshCw,
  Scissors,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { LegacyFormatBanner } from "@/components/MaterialWarnings";
import { ObsidianVaultSyncModal } from "@/components/ObsidianVaultSyncModal";
import { QuickClipModal } from "@/components/QuickClipModal";
import { ImportOutline } from "@/components/review/ImportOutline";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { isLegacyFormatError, useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface MaterialImportPanelProps {
  courseId?: string | null;
  compact?: boolean;
  prominentActions?: boolean;
  onBeforeBatchImport?: (
    paths: string[],
    sourceDir?: string | null,
  ) => Promise<string | null | undefined> | string | null | undefined;
  onImported?: (material: Material) => void;
  onBatchComplete?: (materials: Material[]) => void;
  onGenerateReviewDoc?: (materials: Material[], batchId: number) => void;
  generateReviewLabel?: string;
}

export function MaterialImportPanel(props: MaterialImportPanelProps) {
  const queue = materialImportQueue(useQueryClient());
  const generation = useStore(queue.workspace, (state) => state.generation);
  return <ImportPanelContents key={generation} {...props} />;
}

function ImportPanelContents({
  courseId = null,
  compact = false,
  prominentActions = false,
  onBeforeBatchImport,
  onImported,
  onBatchComplete,
  onGenerateReviewDoc,
  generateReviewLabel,
}: MaterialImportPanelProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const optionsId = useId();
  const [optionsOpen, setOptionsOpen] = useState(false);

  const [filePath, setFilePath] = useState("");
  const [dragging, setDragging] = useState(false);
  const [scans, setScans] = useState(0);
  const queue = materialImportQueue(qc);
  const openTasks = useTaskDrawerStore((state) => state.openDrawer);
  // A new topic doesn't have its course id yet. Standalone files also use
  // null, but belong exclusively to the single-file workspace.
  const awaitingCourse = courseId === null && Boolean(onBeforeBatchImport);
  const active = useStore(queue.batches, (batches) => awaitingCourse ? undefined :
    batches.find((b) => b.courseId === courseId && b.state === "running")
      ?? batches.find((b) => b.courseId === courseId && b.state === "queued"),
  );
  const restoring = useStore(queue.workspace, (state) => state.restoring);
  const importing = restoring || Boolean(active) || scans > 0;
  const progress = active?.progress;
  const batch = useStore(queue.batches, (batches) =>
    awaitingCourse ? undefined : batches.find((b) => b.courseId === courseId),
  );
  const completed =
    !importing && batch?.state === "completed" && !batch.bundling && batch.ready.length
      ? batch
      : null;
  const [warnings, setWarnings] = useState<{ code: string; message: string }[]>([]);
  const [eventBatchId, setEventBatchId] = useState<number | null>(null);
  const [dedupId, setDedupId] = useState<string | null>(null);
  const [readyMaterial, setReadyMaterial] = useState<Material | null>(null);
  const receivingEvents = active?.state === "running" && active.id === eventBatchId;
  const latest = completed?.ready.at(-1) ?? (receivingEvents ? readyMaterial : null);
  const showDedup = dedupId && (receivingEvents ||
    (completed?.id === eventBatchId && completed.ready.some((m) => m.id === dedupId)));
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [legacyErrorDetail, setLegacyErrorDetail] = useState<string | null>(null);
  const [obsidianSyncOpen, setObsidianSyncOpen] = useState(false);
  const [quickClipOpen, setQuickClipOpen] = useState(false);

  const mountedRef = useRef(true);
  const latestContextRef = useRef({ courseId, onBeforeBatchImport, onImported, onBatchComplete });
  useEffect(() => {
    latestContextRef.current = { courseId, onBeforeBatchImport, onImported, onBatchComplete };
  }, [courseId, onBeforeBatchImport, onImported, onBatchComplete]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      queue.detach(mountedRef);
    };
  }, [queue]);

  const enqueueImports = useCallback(
    (
      rawPaths: string[],
      options?: { expandDirectories?: boolean; sourceDir?: string | null },
    ) => queue.prepare(async () => {
      const request = latestContextRef.current;
      const normalizedPaths = rawPaths.map((p) => p.trim()).filter(Boolean);
      if (normalizedPaths.length === 0) return;

      let resolvedPaths = normalizedPaths;
      if (options?.expandDirectories) {
        setScans((count) => count + 1);
        setErrorMsg(null);
        try {
          const scanned = await api.materialScanPaths(normalizedPaths);
          if (Array.isArray(scanned)) {
            resolvedPaths = scanned;
          }
        } catch (err) {
          // A directory is not a file. Preserve the scan error instead of
          // creating an empty course and sending the folder to the parser.
          if (mountedRef.current && request.courseId === latestContextRef.current.courseId) {
            setErrorMsg(errorText(err));
          }
          return;
        } finally {
          if (mountedRef.current) setScans((count) => count - 1);
        }
      }

      if (resolvedPaths.length === 0) {
        if (mountedRef.current) {
          setErrorMsg(t("import.folderEmpty"));
        }
        return;
      }

      let destination = request.courseId;
      if (request.onBeforeBatchImport) {
        try {
          const override = await request.onBeforeBatchImport(resolvedPaths, options?.sourceDir ?? null);
          if (override !== undefined) destination = override;
        } catch (err) {
          if (mountedRef.current) setErrorMsg(errorText(err));
          return;
        }
      }

      const visible = () => mountedRef.current && latestContextRef.current.courseId === destination;
      const showFailure = (err: unknown) => {
        if (!visible()) return;
        if (isLegacyFormatError(err)) {
          setLegacyErrorDetail((err as { message: string }).message || "");
        } else {
          setErrorMsg(errorText(err));
        }
      };
      queue.submit({
        owner: mountedRef,
        paths: resolvedPaths,
        courseId: destination,
        enableVision: false,
        onStart(path, batchId) {
          if (!visible()) return;
          setEventBatchId(batchId);
          setFilePath(path);
          setWarnings([]);
          setDedupId(null);
          setReadyMaterial(null);
          setErrorMsg(null);
          setLegacyErrorDetail(null);
        },
        onEvent(ev) {
          if (!visible()) return;
          if (ev.type === "deduplicated") setDedupId(ev.materialId);
          if (ev.type === "warning") setWarnings((prev) => [...prev, { code: ev.code, message: ev.message }]);
          if (ev.type === "ready") setReadyMaterial(ev.material);
          if (ev.type === "error") showFailure(ev);
        },
        onFailure: showFailure,
        onImported(material) {
          if (!visible()) return;
          setReadyMaterial(material);
          setFilePath("");
          return latestContextRef.current.onImported?.(material);
        },
        onComplete(materials) {
          if (!visible()) return;
          return latestContextRef.current.onBatchComplete?.(materials);
        },
      });
    }),
    [queue, t, errorText],
  );

  useEffect(() => {
    if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
      return;
    }
    let active = true;
    let unlisten: (() => void) | undefined;

    try {
      getCurrentWebview()
        .onDragDropEvent((event) => {
          if (!active) return;
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setDragging(true);
          } else if (payload.type === "leave") {
            setDragging(false);
          } else if (payload.type === "drop") {
            setDragging(false);
            if (payload.paths.length > 0) {
              void enqueueImports(payload.paths, {
                expandDirectories: true,
                sourceDir: payload.paths.length === 1 ? payload.paths[0] : null,
              });
            }
          }
        })
        .then((fn) => {
          if (active) unlisten = fn;
          else fn();
        })
        .catch(() => {
          // Ignore outside Tauri runtime
        });
    } catch {
      // Ignore outside Tauri window metadata context
    }

    return () => {
      active = false;
      unlisten?.();
    };
  }, [enqueueImports]);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (importing) return;
    void enqueueImports([filePath], { expandDirectories: true });
  };

  const handleBrowse = () => queue.prepare(async () => {
    if (importing) return;
    setErrorMsg(null);
    try {
      const selected = (await open({
        multiple: true,
        filters: [
          {
            name: t("import.fileFilterName"),
            extensions: ["pdf", "pptx", "docx", "epub", "md", "txt", "ppt", "doc"],
          },
        ],
      })) as string | string[] | null;
      const pickedList = Array.isArray(selected)
        ? selected.filter((item): item is string => typeof item === "string" && Boolean(item.trim()))
        : typeof selected === "string" && selected.trim()
          ? [selected]
          : [];
      if (pickedList.length > 0) {
        setFilePath(pickedList[0]);
        await enqueueImports(pickedList);
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  });

  const handleBrowseFolder = () => queue.prepare(async () => {
    if (importing) return;
    setErrorMsg(null);
    try {
      const selected = (await open({
        directory: true,
        multiple: false,
      })) as string | string[] | null;
      const pickedDir = Array.isArray(selected)
        ? selected.find((item): item is string => typeof item === "string" && Boolean(item.trim()))
        : typeof selected === "string" && selected.trim()
          ? selected.trim()
          : null;
      if (pickedDir) {
        await enqueueImports([pickedDir], {
          expandDirectories: true,
          sourceDir: pickedDir,
        });
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  });

  const pct =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.done / progress.total) * 100))
      : 0;
  const pendingStage = progress && progress.total <= 0;
  const stageLabel = progress && t(`import.stages.${progress.stage}`, { defaultValue: progress.stage });

  return (
    <div
      data-testid="material-import-panel"
      className={cn(
        "rounded-2xl border border-dashed transition-all",
        dragging ? "border-primary bg-primary/8" : "ks-glass-surface",
        compact ? "p-3" : "p-4",
      )}
    >
      <form onSubmit={handleSubmit} className="space-y-3">
        <div className="ks-hint flex items-center gap-2 text-[13px]">
          <FileUp aria-hidden="true" className="size-4 shrink-0 text-primary" />
          <span>{dragging ? t("import.dropping") : compact ? t("courses.dropHint") : t("import.dropHint")}</span>
        </div>

        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Button
            type="button"
            variant={prominentActions ? "default" : "outline"}
            size="sm"
            data-testid="import-browse-files-btn"
            disabled={importing}
            onClick={() => void handleBrowse()}
            className="shrink-0"
          >
            <FolderOpen className="size-4" />
            {t("import.browse")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="import-browse-folder-btn"
            disabled={importing}
            onClick={() => void handleBrowseFolder()}
            className="shrink-0"
          >
            <FolderInput className="size-4" />
            {t("import.browseFolder")}
          </Button>
          {compact && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              data-testid="import-options-toggle"
              aria-expanded={optionsOpen}
              aria-controls={optionsId}
              onClick={() => setOptionsOpen(!optionsOpen)}
            >
              {t("courses.importOptions")}
              <ChevronDown className={cn(optionsOpen && "rotate-180")} />
            </Button>
          )}
        </div>
        <div id={optionsId} hidden={compact && !optionsOpen} className="space-y-3">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="import-obsidian-sync-btn"
              disabled={importing}
              onClick={() => setObsidianSyncOpen(true)}
              className="shrink-0"
            >
              <RefreshCw className="size-4" />
              {t("import.obsidianSyncBtn")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="import-quick-clip-btn"
              disabled={importing}
              onClick={() => setQuickClipOpen(true)}
              className="shrink-0"
            >
              <Scissors className="size-4" />
              {t("import.quickClipBtn")}
            </Button>
            <Input
              value={filePath}
              onChange={(e) => setFilePath(e.target.value)}
              placeholder={t("import.pathPlaceholder")}
              aria-label={t("import.pathLabel")}
              disabled={importing}
              className="min-w-0 flex-[1_1_14rem]"
            />
            <Button type="submit" size="sm" disabled={importing || !filePath.trim()} className="shrink-0">
              {importing ? t("import.importing") : t("import.start")}
            </Button>
          </div>
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            {t("reviewV1.importHint")}
          </div>
        </div>
      </form>

      {scans > 0 && (
        <p role="status" data-testid="import-scanning" className="mt-3 flex items-center gap-2 text-xs text-primary">
          <RefreshCw className="size-3.5 motion-safe:animate-spin" aria-hidden="true" />
          {t("import.scanning")}
        </p>
      )}

      {active && (
        <div
          data-testid="import-batch-progress"
          className="mt-3 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-xs font-medium text-primary"
        >
          <span className="truncate">
            {active.state === "queued" ? t("import.queued", { count: active.total }) :
              active.total > 1 ? t("import.batchProgress", {
                current: active.current,
                total: active.total,
                fileName: active.fileName,
              }) : active.fileName}
          </span>
          <button type="button" className="underline underline-offset-4" onClick={() => openTasks(null)}>
            {t("import.openQueue")}
          </button>
        </div>
      )}

      {progress && (
        <div className="mt-3 space-y-1.5" data-testid="import-progress">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>
              {pendingStage ? stageLabel : t("import.progress", {
                stage: stageLabel,
                done: progress.done,
                total: progress.total,
              })}
            </span>
            {!pendingStage && <span>{pct}%</span>}
          </div>
          <div role="progressbar" aria-label={stageLabel ?? undefined} aria-valuenow={pendingStage ? undefined : pct}
            className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className={cn("h-full bg-primary transition-all duration-200", pendingStage && "motion-safe:animate-pulse")}
              style={{ width: pendingStage ? "100%" : `${pct}%` }}
            />
          </div>
        </div>
      )}

      {showDedup && (
        <div
          data-testid="import-deduplicated"
          className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-sky-500/40 bg-sky-500/10 px-3 py-2 text-xs text-sky-900 dark:text-sky-200"
        >
          <span className="flex items-center gap-2">
            <Info className="size-4 shrink-0" />
            {t("import.deduplicated")}
          </span>
          <Link to={`/reader/${dedupId}`} className={buttonVariants({ variant: "outline", size: "sm" })}>
            {t("import.openMaterial")}
          </Link>
        </div>
      )}

      {warnings.map((w, idx) => (
        <div
          key={`${w.code}-${idx}`}
          data-testid={`import-warning-${w.code}`}
          className="mt-2 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:text-amber-200"
        >
          {t(`import.warnings.${w.code}`, { defaultValue: w.message || w.code })}
        </div>
      ))}

      {latest && (completed || !dedupId) && (
        <div
          data-testid={completed && onGenerateReviewDoc ? "import-review-doc-cta" : undefined}
          className="@container/actions mt-3 flex flex-wrap items-center gap-2 rounded-xl border border-primary/35 bg-primary/10 px-3 py-2.5 text-xs"
        >
          <span data-testid="import-ready" className="mr-auto flex min-w-0 items-center gap-2 text-foreground">
            <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
            <span className="truncate">
              {completed && completed.ready.length > 1
                ? t("import.batchReadySummary", { count: completed.ready.length })
                : <>{t("import.ready")} · {latest.title}</>}
            </span>
          </span>
          {courseId === null && completed && completed.failures.length > 0 && (
            <span>{t("reviewV1.partialImport", { count: completed.failures.length })}</span>
          )}
          {!completed && !dedupId && (
            <Link
              to={`/reader/${encodeURIComponent(latest.id)}`}
              title={latest.title}
              className={buttonVariants({ variant: "outline", size: "sm" })}
            >
              {t("import.openMaterial")}
            </Link>
          )}
          {completed && (
            <ImportOutline key={completed.id} materials={completed.ready}>
              {onGenerateReviewDoc && (
                <Button
                  type="button"
                  size="sm"
                  data-testid="import-generate-review-doc-btn"
                  onClick={() => onGenerateReviewDoc(completed.ready, completed.id)}
                >
                  <BookOpenCheck className="size-3.5" />
                  {generateReviewLabel ?? t(courseId && completed.ready.length > 1
                    ? "import.generateCourseGuide"
                    : "import.generateReviewDoc")}
                </Button>
              )}
              <ImportStudyActions courseId={courseId} materials={completed.ready} />
            </ImportOutline>
          )}
        </div>
      )}

      {legacyErrorDetail !== null && (
        <div className="mt-3">
          <LegacyFormatBanner detail={legacyErrorDetail} />
        </div>
      )}

      {!importing && batch?.state === "completed" && batch.failures.length > 0 && (
        <div data-testid="import-batch-failures" className="mt-3 flex min-w-0 flex-wrap items-center gap-2 text-xs">
          <span role="status" className="min-w-0 truncate text-destructive">
            {t("import.queueResult", { success: batch.total - batch.failures.length, failed: batch.failures.length })}
            {" · "}{importFileName(batch.failures[0].path)}
          </span>
          <button type="button" className="underline underline-offset-4" onClick={() => openTasks(null)}>
            {t("import.failureDetails")}
          </button>
          <Button type="button" size="sm" variant="outline" disabled={batch.bundling} onClick={() => queue.retry(batch.id)}>
            <RefreshCw />{t("import.retryFailed")}
          </Button>
        </div>
      )}

      {errorMsg && (
        <div
          role="alert"
          data-testid="import-error"
          className="mt-3 flex items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
          <AlertCircle className="size-4 shrink-0" />
          <span>{errorMsg}</span>
        </div>
      )}

      <ObsidianVaultSyncModal
        isOpen={obsidianSyncOpen}
        onClose={() => setObsidianSyncOpen(false)}
        courseId={courseId}
        enableVision={false}
        onSynced={(res) => {
          const readyMats = res.items
            .map((item) => item.material)
            .filter((mat) => mat.parseStatus === "ready");
          if (readyMats.length > 0) {
            setReadyMaterial(readyMats[readyMats.length - 1]);
            queue.addCompleted(courseId, readyMats);
            onBatchComplete?.(readyMats);
          }
        }}
      />

      <QuickClipModal
        isOpen={quickClipOpen}
        onClose={() => setQuickClipOpen(false)}
        courseId={courseId}
        onClipped={(mat) => {
          setDedupId(null);
          setErrorMsg(null);
          setReadyMaterial(mat);
          if (mat.parseStatus === "ready") {
            queue.addCompleted(courseId, [mat]);
          }
          onImported?.(mat);
        }}
      />
    </div>
  );
}

function ImportStudyActions({ courseId, materials }: { courseId: string | null; materials: Material[] }) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState("");
  const current = materials.find((item) => item.id === selection) ?? materials[0];
  const path = courseId ? `/courses/${encodeURIComponent(courseId)}` : "/files";
  const id = encodeURIComponent(current.id);
  return (
    <div
      role="group"
      aria-label={t("import.studyMaterial")}
      className={cn(
        "flex min-w-0 max-w-full flex-wrap items-center gap-2",
        materials.length > 1 && "basis-full @4xl/actions:basis-auto",
      )}
    >
      {materials.length > 1 && (
        <label className="flex min-w-[min(10rem,100%)] flex-1 items-center gap-2 text-muted-foreground @4xl/actions:flex-none">
          <span className="sr-only @xl/actions:not-sr-only">{t("import.studyMaterial")}</span>
          <select
            className="h-8 w-0 min-w-0 flex-1 truncate rounded-lg border border-border bg-background px-2 text-foreground @4xl/actions:w-48 @4xl/actions:flex-none"
            value={current.id}
            title={current.title}
            onChange={(event) => setSelection(event.target.value)}
          >
            {materials.map((material) => (
              <option key={material.id} value={material.id}>{material.title}</option>
            ))}
          </select>
        </label>
      )}
      <Link
        to={`/reader/${id}`}
        data-testid="import-study"
        title={current.title}
        className={buttonVariants({ variant: "outline", size: "sm" })}
      >
        <BookOpen aria-hidden="true" />
        {t("import.study")}
      </Link>
      <Link
        to={`${path}?tab=practice&materialId=${id}`}
        data-testid="import-practice"
        title={current.title}
        className={buttonVariants({ variant: "outline", size: "sm" })}
      >
        <ListChecks aria-hidden="true" />
        {t("import.practice")}
      </Link>
    </div>
  );
}
