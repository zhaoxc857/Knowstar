import { useCallback, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useStore } from "zustand";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useQueryClient } from "@tanstack/react-query";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  BookOpenCheck,
  CheckCircle2,
  ChevronDown,
  FileUp,
  FolderInput,
  FolderOpen,
  Info,
  RefreshCw,
  Scissors,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { LegacyFormatBanner } from "@/components/MaterialWarnings";
import { ObsidianVaultSyncModal } from "@/components/ObsidianVaultSyncModal";
import { QuickClipModal } from "@/components/QuickClipModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input, Label } from "@/components/ui/form";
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
  onGenerateReviewDoc?: (materials: Material[]) => void;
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
  const visionCheckboxId = useId();
  const optionsId = useId();
  const [optionsOpen, setOptionsOpen] = useState(false);

  const [filePath, setFilePath] = useState("");
  const [enableVision, setEnableVision] = useState(false);
  const [dragging, setDragging] = useState(false);
  const queue = materialImportQueue(qc);
  const openTasks = useTaskDrawerStore((state) => state.openDrawer);
  const active = useStore(queue.batches, (batches) =>
    batches.find((b) => b.courseId === courseId && b.state === "running")
      ?? batches.find((b) => b.courseId === courseId && b.state === "queued"),
  );
  const restoring = useStore(queue.workspace, (state) => state.restoring);
  const importing = restoring || Boolean(active);
  const progress = active?.progress;
  const [importedBatch, setImportedBatch] = useState<Material[]>([]);
  const [warnings, setWarnings] = useState<{ code: string; message: string }[]>([]);
  const [dedupId, setDedupId] = useState<string | null>(null);
  const [readyMaterial, setReadyMaterial] = useState<Material | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [legacyErrorDetail, setLegacyErrorDetail] = useState<string | null>(null);
  const [obsidianSyncOpen, setObsidianSyncOpen] = useState(false);
  const [quickClipOpen, setQuickClipOpen] = useState(false);

  const mountedRef = useRef(true);
  const latestContextRef = useRef({ courseId, enableVision, onBeforeBatchImport, onImported, onBatchComplete });
  useEffect(() => {
    latestContextRef.current = { courseId, enableVision, onBeforeBatchImport, onImported, onBatchComplete };
  }, [courseId, enableVision, onBeforeBatchImport, onImported, onBatchComplete]);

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
        try {
          const scanned = await api.materialScanPaths(normalizedPaths);
          if (Array.isArray(scanned)) {
            resolvedPaths = scanned;
          }
        } catch {
          // Fallback to raw paths when scan IPC is unavailable (e.g. unit tests)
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
      if (mountedRef.current) setImportedBatch([]);
      queue.submit({
        owner: mountedRef,
        paths: resolvedPaths,
        courseId: destination,
        enableVision: request.enableVision,
        onStart(path) {
          if (!visible()) return;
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
          setImportedBatch(materials);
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
            <input
              id={visionCheckboxId}
              type="checkbox"
              checked={enableVision}
              onChange={(e) => setEnableVision(e.target.checked)}
              disabled={importing}
              className="size-3.5 cursor-pointer rounded border-input accent-primary"
            />
            <Label
              htmlFor={visionCheckboxId}
              className="cursor-pointer text-xs font-normal text-muted-foreground"
            >
              {t("import.enableVision")}
            </Label>
          </div>
        </div>
      </form>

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

      {importing && progress && (
        <div className="mt-3 space-y-1.5" data-testid="import-progress">
          <div className="flex items-center justify-between text-xs text-muted-foreground">
            <span>
              {t("import.progress", {
                stage: t(`import.stages.${progress.stage}`, { defaultValue: progress.stage }),
                done: progress.done,
                total: progress.total,
              })}
            </span>
            <span>{pct}%</span>
          </div>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className="h-full bg-primary transition-all duration-200"
              style={{ width: `${pct}%` }}
            />
          </div>
        </div>
      )}

      {dedupId && (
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

      {readyMaterial && !dedupId && (
        <div
          data-testid="import-ready"
          className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-900 dark:text-emerald-200"
        >
          <span className="flex items-center gap-2">
            <CheckCircle2 className="size-4 shrink-0" />
            {t("import.ready")}: <strong className="font-medium">{readyMaterial.title}</strong>
          </span>
          <Link
            to={`/reader/${readyMaterial.id}`}
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            {t("import.openMaterial")}
          </Link>
        </div>
      )}

      {!importing && importedBatch.length > 0 && onGenerateReviewDoc && (
        <div
          data-testid="import-review-doc-cta"
          className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-primary/35 bg-primary/10 px-3 py-2.5 text-xs"
        >
          <span className="flex items-center gap-2 text-foreground">
            <BookOpenCheck className="size-4 shrink-0 text-primary" />
            <span>{t("import.batchReadySummary", { count: importedBatch.length })}</span>
          </span>
          <Button
            type="button"
            size="sm"
            data-testid="import-generate-review-doc-btn"
            onClick={() => onGenerateReviewDoc(importedBatch)}
          >
            <BookOpenCheck className="size-3.5" />
            {generateReviewLabel ?? t("import.generateReviewDoc")}
          </Button>
        </div>
      )}

      {legacyErrorDetail !== null && (
        <div className="mt-3">
          <LegacyFormatBanner detail={legacyErrorDetail} />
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
        enableVision={enableVision}
        onSynced={(res) => {
          const readyMats = res.items
            .map((item) => item.material)
            .filter((mat) => mat.parseStatus === "ready");
          if (readyMats.length > 0) {
            setReadyMaterial(readyMats[readyMats.length - 1]);
            setImportedBatch(readyMats);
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
            setImportedBatch([mat]);
          }
          onImported?.(mat);
        }}
      />
    </div>
  );
}
