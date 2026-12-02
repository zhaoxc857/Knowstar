import { useEffect, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertCircle, CheckCircle2, FileUp, FolderOpen, Info } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { LegacyFormatBanner } from "@/components/MaterialWarnings";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input, Label } from "@/components/ui/form";
import { isLegacyFormatError, LEGACY_FORMAT_ERROR_CODE, useErrorText } from "@/lib/errors";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface MaterialImportPanelProps {
  courseId?: string | null;
  compact?: boolean;
  onImported?: (material: Material) => void;
}

export function MaterialImportPanel({ courseId = null, compact = false, onImported }: MaterialImportPanelProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();

  const [filePath, setFilePath] = useState("");
  const [enableVision, setEnableVision] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [importing, setImporting] = useState(false);
  const [progress, setProgress] = useState<{ stage: string; done: number; total: number } | null>(null);
  const [warnings, setWarnings] = useState<{ code: string; message: string }[]>([]);
  const [dedupId, setDedupId] = useState<string | null>(null);
  const [readyMaterial, setReadyMaterial] = useState<Material | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [legacyErrorDetail, setLegacyErrorDetail] = useState<string | null>(null);

  const runImport = async (rawPath: string) => {
    const trimmed = rawPath.trim();
    if (!trimmed || importing) return;

    setImporting(true);
    setProgress(null);
    setWarnings([]);
    setDedupId(null);
    setReadyMaterial(null);
    setErrorMsg(null);
    setLegacyErrorDetail(null);

    try {
      const mat = await api.materialImport(
        { path: trimmed, courseId, enableVision },
        (ev: ImportEvent) => {
          if (ev.type === "progress") {
            setProgress({ stage: ev.stage, done: ev.done, total: ev.total });
          } else if (ev.type === "deduplicated") {
            setDedupId(ev.materialId);
          } else if (ev.type === "warning") {
            setWarnings((prev) => [...prev, { code: ev.code, message: ev.message }]);
          } else if (ev.type === "ready") {
            setReadyMaterial(ev.material);
          } else if (ev.type === "error") {
            if (ev.code === LEGACY_FORMAT_ERROR_CODE) {
              setLegacyErrorDetail(ev.message);
            } else {
              setErrorMsg(errorText({ code: ev.code, message: ev.message }));
            }
          }
        },
      );
      setReadyMaterial((prev) => prev ?? mat);
      setFilePath("");
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["usageSummary"] }),
        qc.invalidateQueries({ queryKey: ["providerBalance"] }),
      ]);
      onImported?.(mat);
    } catch (err) {
      if (isLegacyFormatError(err)) {
        setLegacyErrorDetail((err as { message: string }).message || "");
      } else {
        setErrorMsg(errorText(err));
      }
    } finally {
      setImporting(false);
    }
  };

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
            const first = payload.paths[0];
            if (first) {
              setFilePath(first);
              void runImport(first);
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [courseId, enableVision]);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    void runImport(filePath);
  };

  const handleBrowse = async () => {
    if (importing) return;
    try {
      const selected = await open({
        multiple: false,
        filters: [
          {
            name: t("import.fileFilterName"),
            extensions: ["pdf", "pptx", "docx", "epub", "md", "txt", "ppt", "doc"],
          },
        ],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        setFilePath(picked);
        void runImport(picked);
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const pct =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.done / progress.total) * 100))
      : 0;

  return (
    <div
      data-testid="material-import-panel"
      className={cn(
        "rounded-xl border border-dashed transition-colors",
        dragging ? "border-primary bg-primary/5" : "border-border bg-card",
        compact ? "p-3" : "p-4",
      )}
    >
      <form onSubmit={handleSubmit} className="space-y-3">
        <div className="flex items-center gap-2 text-xs text-muted-foreground">
          <FileUp className="size-4 text-primary" />
          <span>{dragging ? t("import.dropping") : t("import.dropHint")}</span>
        </div>

        <div className="flex flex-col gap-2 sm:flex-row">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={importing}
            onClick={() => void handleBrowse()}
            className="shrink-0"
          >
            <FolderOpen className="size-4" />
            {t("import.browse")}
          </Button>
          <Input
            value={filePath}
            onChange={(e) => setFilePath(e.target.value)}
            placeholder={t("import.pathPlaceholder")}
            aria-label={t("import.pathLabel")}
            disabled={importing}
          />
          <Button type="submit" size="sm" disabled={importing || !filePath.trim()} className="shrink-0">
            {importing ? t("import.importing") : t("import.start")}
          </Button>
        </div>

        <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
          <input
            type="checkbox"
            checked={enableVision}
            onChange={(e) => setEnableVision(e.target.checked)}
            disabled={importing}
            className="size-3.5 rounded border-input accent-primary"
          />
          <Label className="cursor-pointer text-xs font-normal text-muted-foreground">
            {t("import.enableVision")}
          </Label>
        </label>
      </form>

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
    </div>
  );
}
