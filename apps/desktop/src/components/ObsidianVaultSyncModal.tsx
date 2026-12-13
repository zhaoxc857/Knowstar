import { useEffect, useId, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  CheckCircle2,
  FolderOpen,
  Loader2,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY } from "@/app/useSettings";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ObsidianVaultNoteEntry,
  type ObsidianVaultSyncResult,
} from "@/lib/ipc";

export interface ObsidianVaultSyncModalProps {
  isOpen: boolean;
  onClose: () => void;
  courseId?: string | null;
  enableVision?: boolean;
  onSynced?: (result: ObsidianVaultSyncResult) => void;
}

export function ObsidianVaultSyncModal({
  isOpen,
  onClose,
  courseId = null,
  enableVision = false,
  onSynced,
}: ObsidianVaultSyncModalProps) {
  if (!isOpen) return null;
  const content = (
    <ObsidianVaultSyncModalInner
      onClose={onClose}
      courseId={courseId}
      enableVision={enableVision}
      onSynced={onSynced}
    />
  );
  if (typeof document !== "undefined" && document.body) {
    return createPortal(content, document.body);
  }
  return content;
}

function ObsidianVaultSyncModalInner({
  onClose,
  courseId,
  enableVision,
  onSynced,
}: Omit<ObsidianVaultSyncModalProps, "isOpen">) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const titleId = useId();
  const vaultInputId = useId();

  const [vaultDraft, setVaultDraft] = useState<string | null>(null);
  const [scanTarget, setScanTarget] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(() => new Set());
  const [syncResult, setSyncResult] = useState<ObsidianVaultSyncResult | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const settingsQuery = useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: async () => (await api.settingsGet()) ?? null,
    staleTime: 30_000,
  });

  const vaultPath = vaultDraft ?? settingsQuery.data?.obsidianVaultPath ?? "";
  const effectiveScanPath = (scanTarget ?? settingsQuery.data?.obsidianVaultPath ?? "").trim();

  useEffect(() => {
    setSelectedPaths(new Set());
  }, [effectiveScanPath]);

  const notesQuery = useQuery({
    queryKey: ["obsidianVaultNotes", effectiveScanPath, courseId ?? null],
    queryFn: () =>
      api.obsidianVaultListNotes({
        vaultPath: effectiveScanPath,
        courseId: courseId ?? null,
      }),
    enabled: Boolean(effectiveScanPath),
    retry: false,
  });

  const notes: ObsidianVaultNoteEntry[] = useMemo(
    () => notesQuery.data ?? [],
    [notesQuery.data],
  );

  const filteredNotes = useMemo(() => {
    const needle = searchQuery.trim().toLowerCase();
    if (!needle) return notes;
    return notes.filter(
      (item) =>
        item.title.toLowerCase().includes(needle) ||
        item.relativePath.toLowerCase().includes(needle),
    );
  }, [notes, searchQuery]);

  const updatedCount = useMemo(
    () => notes.filter((item) => item.needsUpdate).length,
    [notes],
  );

  const syncMutation = useMutation({
    mutationFn: (relativePaths: string[]) =>
      api.obsidianVaultSyncNotes({
        vaultPath: effectiveScanPath || null,
        relativePaths,
        courseId: courseId ?? null,
        enableVision,
      }),
    onMutate: () => {
      setErrorMsg(null);
      setSyncResult(null);
    },
    onSuccess: async (res) => {
      setSyncResult(res);
      setSelectedPaths(new Set());
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["usageSummary"] }),
        qc.invalidateQueries({ queryKey: ["providerBalance"] }),
        qc.invalidateQueries({ queryKey: ["obsidianVaultNotes"] }),
      ]);
      onSynced?.(res);
    },
    onError: (err) => setErrorMsg(errorText(err)),
  });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !syncMutation.isPending) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, syncMutation.isPending]);

  const handleBrowseVault = async () => {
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
        setVaultDraft(pickedDir);
        setScanTarget(pickedDir);
        setSelectedPaths(new Set());
        setSyncResult(null);
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const handleScan = () => {
    const trimmed = vaultPath.trim();
    if (!trimmed) return;
    setErrorMsg(null);
    setSyncResult(null);
    if (trimmed === effectiveScanPath) {
      void notesQuery.refetch();
    } else {
      setScanTarget(trimmed);
      setSelectedPaths(new Set());
    }
  };

  const toggleNote = (relPath: string) => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(relPath)) next.delete(relPath);
      else next.add(relPath);
      return next;
    });
  };

  const selectUpdated = () => {
    setSelectedPaths(
      new Set(notes.filter((item) => item.needsUpdate).map((item) => item.relativePath)),
    );
  };

  const selectAllFiltered = () => {
    setSelectedPaths(new Set(filteredNotes.map((item) => item.relativePath)));
  };

  const clearSelection = () => setSelectedPaths(new Set());

  return (
    <div
      data-testid="obsidian-sync-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !syncMutation.isPending) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="obsidian-sync-modal"
        className="ks-glass-dense flex max-h-[88vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-border"
      >
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-4">
          <div className="min-w-0">
            <h2 id={titleId} className="text-base font-semibold">
              {t("import.obsidianSync.title")}
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t("import.obsidianSync.desc")}
            </p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={syncMutation.isPending}
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          <div className="space-y-1.5">
            <Label htmlFor={vaultInputId}>{t("import.obsidianSync.vaultLabel")}</Label>
            <div className="flex flex-wrap gap-2">
              <Input
                id={vaultInputId}
                data-testid="obsidian-sync-vault-input"
                value={vaultPath}
                disabled={syncMutation.isPending}
                onChange={(e) => setVaultDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    handleScan();
                  }
                }}
                placeholder={t("import.obsidianSync.vaultPlaceholder")}
                className="min-w-0 flex-1"
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="obsidian-sync-browse-btn"
                disabled={syncMutation.isPending}
                onClick={() => void handleBrowseVault()}
              >
                <FolderOpen className="size-4" />
                {t("import.obsidianSync.browseVault")}
              </Button>
              <Button
                type="button"
                size="sm"
                data-testid="obsidian-sync-scan-btn"
                disabled={syncMutation.isPending || !vaultPath.trim() || notesQuery.isFetching}
                onClick={handleScan}
              >
                {notesQuery.isFetching ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <RefreshCw className="size-4" />
                )}
                {t("import.obsidianSync.loadNotes")}
              </Button>
            </div>
          </div>

          {notesQuery.isError && (
            <div
              role="alert"
              data-testid="obsidian-sync-scan-error"
              className="flex items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
            >
              <AlertCircle className="size-4 shrink-0" />
              <span>{errorText(notesQuery.error)}</span>
            </div>
          )}

          {effectiveScanPath && !notesQuery.isError && (
            <div className="space-y-2.5">
              <div className="flex flex-wrap items-center gap-2">
                <div className="relative min-w-[200px] flex-1">
                  <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
                  <Input
                    data-testid="obsidian-sync-search"
                    value={searchQuery}
                    onChange={(e) => setSearchQuery(e.target.value)}
                    placeholder={t("import.obsidianSync.searchPlaceholder")}
                    className="h-8 pl-8 text-xs"
                  />
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="obsidian-sync-select-updated"
                  disabled={updatedCount === 0 || syncMutation.isPending}
                  onClick={selectUpdated}
                >
                  {t("import.obsidianSync.selectUpdated", { count: updatedCount })}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="obsidian-sync-select-all"
                  disabled={filteredNotes.length === 0 || syncMutation.isPending}
                  onClick={selectAllFiltered}
                >
                  {t("import.obsidianSync.selectAll")}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  data-testid="obsidian-sync-clear-selection"
                  disabled={selectedPaths.size === 0 || syncMutation.isPending}
                  onClick={clearSelection}
                >
                  {t("import.obsidianSync.clearSelection")}
                </Button>
              </div>

              {notesQuery.isLoading ? (
                <div className="flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" />
                  <span>{t("import.obsidianSync.loadNotes")}</span>
                </div>
              ) : filteredNotes.length === 0 ? (
                <div className="rounded-xl border border-dashed border-border p-6 text-center text-xs text-muted-foreground">
                  {t("import.obsidianSync.emptyNotes")}
                </div>
              ) : (
                <div className="max-h-72 space-y-1 overflow-y-auto rounded-xl border border-border p-2">
                  {filteredNotes.map((entry) => {
                    const checked = selectedPaths.has(entry.relativePath);
                    return (
                      <label
                        key={entry.relativePath}
                        data-testid="obsidian-sync-note-row"
                        className="flex cursor-pointer items-center justify-between gap-3 rounded-lg px-2.5 py-2 text-xs transition-colors hover:bg-accent/50"
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={syncMutation.isPending}
                            onChange={() => toggleNote(entry.relativePath)}
                            className="size-3.5 shrink-0 rounded border-input accent-primary"
                          />
                          <div className="min-w-0">
                            <div className="truncate font-medium text-foreground">
                              {entry.title}
                            </div>
                            <div className="truncate text-[11px] text-muted-foreground">
                              {entry.relativePath}
                            </div>
                          </div>
                        </div>
                        <div className="shrink-0">
                          {entry.needsUpdate ? (
                            <Badge className="bg-amber-500/15 text-amber-700 dark:text-amber-300">
                              {t("import.obsidianSync.badgeNeedsUpdate")}
                            </Badge>
                          ) : entry.syncedMaterialId ? (
                            <Badge className="bg-emerald-500/15 text-emerald-700 dark:text-emerald-300">
                              {t("import.obsidianSync.badgeSynced")}
                            </Badge>
                          ) : null}
                        </div>
                      </label>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {errorMsg && (
            <div
              role="alert"
              data-testid="obsidian-sync-error"
              className="flex items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
            >
              <AlertCircle className="size-4 shrink-0" />
              <span>{errorMsg}</span>
            </div>
          )}

          {syncResult && (
            <div
              role="status"
              data-testid="obsidian-sync-success"
              className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="size-4 shrink-0" />
              <span>
                {t("import.obsidianSync.syncSuccess", {
                  created: syncResult.createdCount,
                  updated: syncResult.updatedCount,
                  unchanged: syncResult.unchangedCount,
                })}
              </span>
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          <Button
            type="button"
            variant="outline"
            disabled={syncMutation.isPending}
            onClick={onClose}
          >
            {t("common.close")}
          </Button>
          <Button
            type="button"
            data-testid="obsidian-sync-submit-btn"
            disabled={!effectiveScanPath || selectedPaths.size === 0 || syncMutation.isPending}
            onClick={() => syncMutation.mutate(Array.from(selectedPaths))}
          >
            {syncMutation.isPending && <Loader2 className="size-4 animate-spin" />}
            {syncMutation.isPending
              ? t("import.obsidianSync.syncing")
              : t("import.obsidianSync.syncBtn", { count: selectedPaths.size })}
          </Button>
        </div>
      </div>
    </div>
  );
}
