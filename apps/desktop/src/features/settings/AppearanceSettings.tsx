import { useCallback, useEffect, useId, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  ChevronDown,
  ChevronUp,
  Film,
  FolderOpen,
  ImagePlus,
  Loader2,
  Palette,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  Sliders,
  Sparkles,
  Trash2,
  Zap,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useWallpaperPowerSave } from "@/app/AppearanceProvider";
import { useSettings } from "@/app/useSettings";
import {
  APPEARANCE_KEY,
  applyAppearanceToDocument,
  BUILTIN_WALLPAPERS,
  isVideoWallpaperRecord,
  resolveWorkshopItemType,
  THEME_PRESETS,
  useAppearance,
  WORKSHOP_SCAN_KEY,
} from "@/app/useAppearance";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Label, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  getKsMediaUrl,
  type AppearanceSettings as AppearanceSettingsModel,
  type ThemePresetId,
  type WallpaperFit,
  type WallpaperRecord,
  type WorkshopWallpaperItem,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

const ACCENT_SWATCHES = [
  "#4f46e5",
  "#0ea5e9",
  "#10b981",
  "#f59e0b",
  "#ec4899",
  "#8b5cf6",
] as const;

const WALLPAPER_FITS: readonly WallpaperFit[] = ["cover", "contain", "fill"] as const;
const APPEARANCE_DEBOUNCE_MS = 200;

function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function AppearanceSettings() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { update: updateSettings } = useSettings();
  const {
    appearance,
    wallpapers,
    isLoading: isAppearanceLoading,
    isImportingWallpaper,
    isDeletingWallpaper,
    applyThemePreset,
    resetAppearance,
    importWallpaper,
    deleteWallpaper,
  } = useAppearance();

  const isWallpaperPaused = useWallpaperPowerSave(Boolean(appearance.reducedTransparency));
  const [wallpaperError, setWallpaperError] = useState<string | null>(null);
  const [workshopError, setWorkshopError] = useState<string | null>(null);
  const [confirmDeleteWallpaper, setConfirmDeleteWallpaper] = useState<WallpaperRecord | null>(
    null,
  );
  const [hasRequestedScan, setHasRequestedScan] = useState<boolean>(
    () => appearance.wallpaperKind === "workshop" || Boolean(appearance.workshopCustomDir),
  );
  const [showAdvancedGlass, setShowAdvancedGlass] = useState(false);

  const debounceTimerRef = useRef<number | null>(null);
  const saveSeqRef = useRef(0);
  const latestDraftRef = useRef<AppearanceSettingsModel | null>(null);

  const cancelPendingDebounce = useCallback(() => {
    if (debounceTimerRef.current !== null) {
      window.clearTimeout(debounceTimerRef.current);
      debounceTimerRef.current = null;
    }
    latestDraftRef.current = null;
  }, []);

  useEffect(() => {
    return () => {
      if (debounceTimerRef.current !== null) {
        window.clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
        const pending = latestDraftRef.current;
        latestDraftRef.current = null;
        if (pending) {
          void api.appearanceSet(pending).catch(() => {});
        }
      }
    };
  }, []);

  const persistAppearanceGuarded = useCallback(
    async (next: AppearanceSettingsModel, seq: number) => {
      try {
        const saved = (await api.appearanceSet(next)) ?? next;
        if (seq !== saveSeqRef.current) return;
        latestDraftRef.current = null;
        qc.setQueryData(APPEARANCE_KEY, saved);
        applyAppearanceToDocument(saved);
      } catch {
        // Ignore transient save errors while preserving current preview or allowing next retry
      }
    },
    [qc],
  );

  const commitAppearanceImmediate = useCallback(
    (patch: Partial<AppearanceSettingsModel>) => {
      cancelPendingDebounce();
      const seq = ++saveSeqRef.current;
      const base =
        qc.getQueryData<AppearanceSettingsModel>(APPEARANCE_KEY) ?? appearance;
      const next: AppearanceSettingsModel = { ...base, ...patch };
      void qc.cancelQueries({ queryKey: APPEARANCE_KEY });
      qc.setQueryData(APPEARANCE_KEY, next);
      applyAppearanceToDocument(next);
      void persistAppearanceGuarded(next, seq);
      return next;
    },
    [appearance, cancelPendingDebounce, persistAppearanceGuarded, qc],
  );

  const previewAndDebounceAppearance = useCallback(
    (patch: Partial<AppearanceSettingsModel>) => {
      const base =
        latestDraftRef.current ??
        qc.getQueryData<AppearanceSettingsModel>(APPEARANCE_KEY) ??
        appearance;
      const next: AppearanceSettingsModel = { ...base, ...patch };
      latestDraftRef.current = next;
      const seq = ++saveSeqRef.current;
      void qc.cancelQueries({ queryKey: APPEARANCE_KEY });
      qc.setQueryData(APPEARANCE_KEY, next);
      applyAppearanceToDocument(next);

      if (debounceTimerRef.current !== null) {
        window.clearTimeout(debounceTimerRef.current);
      }
      debounceTimerRef.current = window.setTimeout(() => {
        debounceTimerRef.current = null;
        void persistAppearanceGuarded(next, seq);
      }, APPEARANCE_DEBOUNCE_MS);
      return next;
    },
    [appearance, persistAppearanceGuarded, qc],
  );

  const fitId = useId();
  const highContrastId = useId();
  const reducedTransId = useId();

  const customWorkshopDir = appearance.workshopCustomDir ?? null;
  const isWorkshopScanEnabled =
    !isAppearanceLoading &&
    (hasRequestedScan ||
      appearance.wallpaperKind === "workshop" ||
      Boolean(appearance.workshopCustomDir));

  const workshopQuery = useQuery({
    queryKey: [...WORKSHOP_SCAN_KEY, customWorkshopDir],
    queryFn: async () =>
      (await api.wallpaperEngineScan(customWorkshopDir)) ?? {
        detectedDirs: [],
        items: [],
      },
    enabled: isWorkshopScanEnabled,
    staleTime: 60_000,
  });

  const handleSelectPreset = (presetId: ThemePresetId) => {
    cancelPendingDebounce();
    saveSeqRef.current += 1;
    applyThemePreset(presetId, (polarity) => {
      updateSettings({ theme: polarity });
    });
  };

  const handleResetDefaults = () => {
    cancelPendingDebounce();
    saveSeqRef.current += 1;
    resetAppearance();
  };

  const handleImportWallpaper = async () => {
    if (isImportingWallpaper) return;
    setWallpaperError(null);
    try {
      const picked = await open({
        multiple: false,
        directory: false,
        filters: [
          {
            name: t("settings.appearance.mediaFilterName"),
            extensions: ["png", "jpg", "jpeg", "webp", "gif", "avif", "mp4", "webm"],
          },
        ],
      });
      const filePath = Array.isArray(picked) ? picked[0] : picked;
      if (typeof filePath !== "string" || !filePath.trim()) return;

      const record = await importWallpaper(filePath.trim());
      if (record) {
        commitAppearanceImmediate({
          themePreset: "custom",
          wallpaperKind: "local",
          wallpaperId: record.id,
        });
      }
    } catch (err) {
      setWallpaperError(errorText(err));
    }
  };

  const handleDeleteWallpaper = async (id: string) => {
    setWallpaperError(null);
    try {
      await deleteWallpaper(id);
    } catch (err) {
      setWallpaperError(errorText(err));
    } finally {
      setConfirmDeleteWallpaper(null);
    }
  };

  const handleScanWorkshop = async () => {
    setWorkshopError(null);
    if (!isWorkshopScanEnabled) {
      setHasRequestedScan(true);
      return;
    }
    try {
      await workshopQuery.refetch();
    } catch (err) {
      setWorkshopError(errorText(err));
    }
  };

  const handlePickWorkshopDirectory = async () => {
    setWorkshopError(null);
    try {
      const picked = await open({
        multiple: false,
        directory: true,
      });
      const dirPath = Array.isArray(picked) ? picked[0] : picked;
      if (typeof dirPath !== "string" || !dirPath.trim()) return;
      const trimmed = dirPath.trim();
      const prevDir = customWorkshopDir;
      commitAppearanceImmediate({ workshopCustomDir: trimmed });
      if (!hasRequestedScan) {
        setHasRequestedScan(true);
      } else if (prevDir === trimmed) {
        await workshopQuery.refetch();
      }
    } catch (err) {
      setWorkshopError(errorText(err));
    }
  };

  const handleApplyWorkshopItem = (item: WorkshopWallpaperItem) => {
    commitAppearanceImmediate({
      themePreset: "custom",
      wallpaperKind: "workshop",
      wallpaperId: item.id,
    });
  };

  const workshopItems = workshopQuery.data?.items ?? [];
  const detectedDirs = workshopQuery.data?.detectedDirs ?? [];
  const isWorkshopScanning =
    workshopQuery.isFetching ||
    (isAppearanceLoading &&
      (hasRequestedScan ||
        appearance.wallpaperKind === "workshop" ||
        Boolean(appearance.workshopCustomDir)));
  const displayWorkshopError =
    workshopError ?? (workshopQuery.error ? errorText(workshopQuery.error) : null);

  return (
    <div className="space-y-4" data-testid="appearance-settings">
      {/* 1. 7 Curated Liquid Glass Theme Presets */}
      <Card>
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <Sparkles className="size-4 text-primary" />
              {t("settings.appearance.presetsTitle")}
            </CardTitle>
            <CardDescription>{t("settings.appearance.presetsDesc")}</CardDescription>
          </div>
          <div className="flex items-center gap-2">
            <span
              data-testid="appearance-power-save-status"
              className={cn(
                "inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-medium",
                isWallpaperPaused
                  ? "border-amber-500/35 bg-amber-500/12 text-amber-600 dark:text-amber-400"
                  : "border-emerald-500/35 bg-emerald-500/12 text-emerald-600 dark:text-emerald-400",
              )}
            >
              <Zap className="size-3" />
              {isWallpaperPaused
                ? t("settings.appearance.powerSavePaused")
                : t("settings.appearance.powerSaveActive")}
            </span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="appearance-reset-btn"
              onClick={handleResetDefaults}
            >
              <RotateCcw className="size-3.5" />
              {t("settings.appearance.resetDefaults")}
            </Button>
          </div>
        </CardHeader>
        <CardContent>
          <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
            {THEME_PRESETS.map((preset) => {
              const active = appearance.themePreset === preset.id;
              const wp = BUILTIN_WALLPAPERS.find((w) => w.id === preset.wallpaperId);
              return (
                <button
                  key={preset.id}
                  type="button"
                  data-testid={`appearance-preset-${preset.id}`}
                  aria-pressed={active}
                  onClick={() => handleSelectPreset(preset.id)}
                  className={cn(
                    "flex flex-col items-start gap-2 rounded-2xl border p-3 text-left transition-all",
                    active
                      ? "ks-glass-pill border-primary ring-1 ring-primary/40"
                      : "ks-glass-surface hover:bg-accent/50",
                  )}
                >
                  <div
                    className="h-10 w-full rounded-xl border border-white/30 shadow-xs"
                    style={{
                      background:
                        wp?.previewGradient ??
                        "linear-gradient(135deg, #6366f1 0%, #0ea5e9 100%)",
                    }}
                  />
                  <div className="flex w-full items-center justify-between gap-1">
                    <span className="truncate text-xs font-semibold text-foreground">
                      {t(`settings.appearance.presets.${preset.id}.title`)}
                    </span>
                    {active && <Check className="size-3.5 shrink-0 text-primary" />}
                  </div>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t(`settings.appearance.presets.${preset.id}.desc`)}
                  </span>
                </button>
              );
            })}
          </div>
        </CardContent>
      </Card>

      {/* 2. Built-in Animated Aurora & Local Image / Video Wallpapers */}
      <Card>
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <ImagePlus className="size-4 text-primary" />
              {t("settings.appearance.wallpaperTitle")}
            </CardTitle>
            <CardDescription>{t("settings.appearance.wallpaperDesc")}</CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              variant={appearance.wallpaperKind === "none" ? "secondary" : "outline"}
              data-testid="appearance-wallpaper-none"
              onClick={() =>
                commitAppearanceImmediate({
                  themePreset: "custom",
                  wallpaperKind: "none",
                  wallpaperId: null,
                })
              }
            >
              {t("settings.appearance.wallpaperNone")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="appearance-wallpaper-import"
              disabled={isImportingWallpaper}
              onClick={() => void handleImportWallpaper()}
            >
              {isImportingWallpaper ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <ImagePlus className="size-3.5" />
              )}
              {t("settings.appearance.importLocalWallpaper")}
            </Button>
          </div>
        </CardHeader>

        <CardContent className="space-y-4">
          {wallpaperError && (
            <div
              role="alert"
              data-testid="appearance-wallpaper-error"
              className="rounded-xl border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {wallpaperError}
            </div>
          )}

          {/* Built-in fluid & mesh wallpapers */}
          <div className="space-y-2">
            <Label className="text-xs text-muted-foreground">
              {t("settings.appearance.builtinWallpapers")}
            </Label>
            <div className="grid gap-2.5 sm:grid-cols-3 lg:grid-cols-6">
              {BUILTIN_WALLPAPERS.map((wp) => {
                const selected =
                  appearance.wallpaperKind === "builtin" &&
                  appearance.wallpaperId === wp.id;
                return (
                  <button
                    key={wp.id}
                    type="button"
                    data-testid={`appearance-builtin-wp-${wp.id}`}
                    aria-pressed={selected}
                    onClick={() =>
                      commitAppearanceImmediate({
                        themePreset: "custom",
                        wallpaperKind: "builtin",
                        wallpaperId: wp.id,
                      })
                    }
                    className={cn(
                      "flex flex-col gap-1.5 rounded-2xl border p-2 text-left transition-all",
                      selected
                        ? "ks-glass-pill border-primary ring-1 ring-primary/40"
                        : "ks-glass-surface hover:bg-accent/50",
                    )}
                  >
                    <div
                      className="h-12 w-full rounded-xl border border-white/25"
                      style={{ background: wp.previewGradient }}
                    />
                    <div className="flex items-center justify-between gap-1 text-xs font-medium">
                      <span className="truncate">
                        {t(`settings.appearance.wallpapers.${wp.id}`)}
                      </span>
                      {selected && <Check className="size-3 shrink-0 text-primary" />}
                    </div>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Local imported images & dynamic MP4/WebM videos */}
          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <Label className="text-xs text-muted-foreground">
                {t("settings.appearance.localWallpapers")}
              </Label>
              {(appearance.wallpaperKind === "local" ||
                appearance.wallpaperKind === "workshop") && (
                <div className="flex items-center gap-2">
                  <Label htmlFor={fitId} className="text-xs text-muted-foreground">
                    {t("settings.appearance.wallpaperFitLabel")}
                  </Label>
                  <Select
                    id={fitId}
                    data-testid="appearance-wallpaper-fit"
                    className="h-7 w-28 text-xs"
                    value={appearance.wallpaperFit}
                    onChange={(e) =>
                      commitAppearanceImmediate({
                        wallpaperFit: e.target.value as WallpaperFit,
                      })
                    }
                  >
                    {WALLPAPER_FITS.map((fit) => (
                      <option key={fit} value={fit}>
                        {t(`settings.appearance.fits.${fit}`)}
                      </option>
                    ))}
                  </Select>
                </div>
              )}
            </div>

            {wallpapers.length === 0 ? (
              <p className="ks-glass-surface rounded-xl border border-dashed p-3 text-xs text-muted-foreground">
                {t("settings.appearance.noLocalWallpapers")}
              </p>
            ) : (
              <div className="grid gap-2 sm:grid-cols-2">
                {wallpapers.map((wp) => {
                  const selected =
                    appearance.wallpaperKind === "local" &&
                    appearance.wallpaperId === wp.id;
                  const isVideo = isVideoWallpaperRecord(wp);
                  return (
                    <div
                      key={wp.id}
                      data-testid={`appearance-local-wp-${wp.id}`}
                      className={cn(
                        "flex items-center justify-between gap-2 rounded-xl border px-3 py-2 text-xs transition-all",
                        selected
                          ? "ks-glass-pill border-primary ring-1 ring-primary/35"
                          : "ks-glass-surface",
                      )}
                    >
                      <button
                        type="button"
                        className="min-w-0 flex-1 text-left"
                        onClick={() =>
                          commitAppearanceImmediate({
                            themePreset: "custom",
                            wallpaperKind: "local",
                            wallpaperId: wp.id,
                          })
                        }
                      >
                        <div className="flex items-center gap-1.5 font-medium text-foreground">
                          {selected && <Check className="size-3.5 shrink-0 text-primary" />}
                          {isVideo && <Film className="size-3.5 shrink-0 text-primary" />}
                          <span className="truncate">{wp.name}</span>
                        </div>
                        <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
                          {wp.width && wp.height && (
                            <span>
                              {wp.width}×{wp.height}
                            </span>
                          )}
                          <span>{formatFileSize(wp.bytesSize)}</span>
                          {isVideo ? (
                            <Badge
                              data-testid={`appearance-local-wp-video-badge-${wp.id}`}
                              className="border-primary/30 bg-primary/15 text-[10px] text-primary"
                            >
                              {t("settings.appearance.videoBadge")}
                            </Badge>
                          ) : (
                            <Badge className="text-[10px] uppercase">
                              {wp.mime.replace("image/", "")}
                            </Badge>
                          )}
                        </div>
                      </button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        data-testid={`appearance-delete-wp-${wp.id}`}
                        aria-label={t("common.delete")}
                        disabled={isDeletingWallpaper}
                        onClick={() => setConfirmDeleteWallpaper(wp)}
                      >
                        <Trash2 className="size-3.5 text-destructive" />
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {/* 3. Steam Wallpaper Engine (Workshop 431960) Browser */}
      <Card data-testid="appearance-workshop-card">
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <Film className="size-4 text-primary" />
              {t("settings.appearance.workshop.title")}
            </CardTitle>
            <CardDescription>{t("settings.appearance.workshop.desc")}</CardDescription>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="appearance-workshop-pick-dir-btn"
              onClick={() => void handlePickWorkshopDirectory()}
            >
              <FolderOpen className="size-3.5" />
              {t("settings.appearance.workshop.pickDirBtn")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="appearance-workshop-scan-btn"
              disabled={isWorkshopScanning}
              onClick={() => void handleScanWorkshop()}
            >
              {isWorkshopScanning ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <RefreshCw className="size-3.5" />
              )}
              {isWorkshopScanning
                ? t("settings.appearance.workshop.scanning")
                : t("settings.appearance.workshop.scanBtn")}
            </Button>
          </div>
        </CardHeader>

        <CardContent className="space-y-3">
          {displayWorkshopError && (
            <div
              role="alert"
              data-testid="appearance-workshop-error"
              className="rounded-xl border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {displayWorkshopError}
            </div>
          )}

          {detectedDirs.length > 0 && (
            <div
              data-testid="appearance-workshop-detected-dirs"
              className="ks-glass-surface flex flex-wrap items-center gap-1.5 rounded-xl border px-3 py-2 text-[11px] text-muted-foreground"
            >
              <span className="font-medium text-foreground">
                {t("settings.appearance.workshop.detectedDirs", {
                  count: detectedDirs.length,
                  dirs: detectedDirs.join(", "),
                })}
              </span>
              {detectedDirs.map((dir) => (
                <Badge key={dir} className="max-w-xs truncate font-mono text-[10px]">
                  {dir}
                </Badge>
              ))}
            </div>
          )}

          {isWorkshopScanning && workshopItems.length === 0 ? (
            <div
              role="status"
              data-testid="appearance-workshop-loading"
              className="ks-glass-surface flex items-center justify-center gap-2 rounded-xl border border-dashed p-4 text-xs text-muted-foreground"
            >
              <Loader2 className="size-3.5 animate-spin text-primary" />
              <span>{t("settings.appearance.workshop.scanning")}</span>
            </div>
          ) : workshopItems.length === 0 ? (
            <p
              data-testid="appearance-workshop-empty"
              className="ks-glass-surface rounded-xl border border-dashed p-4 text-center text-xs text-muted-foreground"
            >
              {t("settings.appearance.workshop.empty")}
            </p>
          ) : (
            <div
              data-testid="appearance-workshop-grid"
              className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3"
            >
              {workshopItems.map((item) => {
                const selected =
                  appearance.wallpaperKind === "workshop" &&
                  appearance.wallpaperId === item.id;
                const itemType = resolveWorkshopItemType(item);
                const typeLabel =
                  itemType === "scene"
                    ? t("settings.appearance.workshop.typeScene")
                    : itemType === "web"
                      ? t("settings.appearance.workshop.typeWeb")
                      : t("settings.appearance.workshop.typeVideo");
                const isAmbient = item.playbackMode === "preview_ambient_fallback";

                return (
                  <button
                    key={item.id}
                    type="button"
                    data-testid={`appearance-workshop-item-${item.id}`}
                    aria-pressed={selected}
                    onClick={() => handleApplyWorkshopItem(item)}
                    className={cn(
                      "group flex flex-col overflow-hidden rounded-2xl border text-left transition-all",
                      selected
                        ? "ks-glass-pill border-primary ring-1 ring-primary/45"
                        : "ks-glass-surface hover:bg-accent/45",
                    )}
                  >
                    <div className="relative h-28 w-full overflow-hidden bg-muted/40">
                      <img
                        src={getKsMediaUrl("workshop", item.id, "preview")}
                        alt={item.title}
                        loading="lazy"
                        className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-105"
                      />
                      <span className="ks-glass-dense absolute top-2 right-2 rounded-full border px-2 py-0.5 text-[10px] font-medium text-foreground">
                        {typeLabel}
                      </span>
                    </div>
                    <div className="flex flex-1 flex-col justify-between gap-1.5 p-3">
                      <div className="flex items-center justify-between gap-1.5">
                        <span className="truncate text-xs font-semibold text-foreground">
                          {item.title}
                        </span>
                        {selected && <Check className="size-3.5 shrink-0 text-primary" />}
                      </div>
                      {isAmbient && (
                        <span className="text-[10px] leading-snug text-muted-foreground">
                          {t("settings.appearance.workshop.ambientFallbackHint")}
                        </span>
                      )}
                    </div>
                  </button>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      {/* 4. Glassmorphism & Readability Sliders (with Progressive Disclosure for Fine Tuning) */}
      <Card>
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <Sliders className="size-4 text-primary" />
              {t("settings.appearance.glassTitle")}
            </CardTitle>
            <CardDescription>{t("settings.appearance.glassDesc")}</CardDescription>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="appearance-advanced-toggle"
            aria-expanded={showAdvancedGlass}
            onClick={() => setShowAdvancedGlass((v) => !v)}
          >
            {showAdvancedGlass ? (
              <ChevronUp className="size-3.5" />
            ) : (
              <ChevronDown className="size-3.5" />
            )}
            {t("common.advancedOptions")}
          </Button>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-4 sm:grid-cols-3">
            <label className="space-y-1.5 text-xs">
              <div className="flex items-center justify-between">
                <span className="font-medium text-foreground">
                  {t("settings.appearance.glassOpacity")}
                </span>
                <span className="tabular-nums text-muted-foreground">
                  {Math.round(appearance.glassOpacity * 100)}%
                </span>
              </div>
              <input
                type="range"
                min={0.35}
                max={0.96}
                step={0.01}
                data-testid="appearance-glass-opacity"
                value={appearance.glassOpacity}
                onChange={(e) =>
                  previewAndDebounceAppearance({
                    themePreset: "custom",
                    glassOpacity: Number(e.target.value),
                  })
                }
                className="w-full accent-primary"
              />
            </label>

            <label className="space-y-1.5 text-xs">
              <div className="flex items-center justify-between">
                <span className="font-medium text-foreground">
                  {t("settings.appearance.glassBlurPx")}
                </span>
                <span className="tabular-nums text-muted-foreground">
                  {Math.round(appearance.glassBlurPx)} px
                </span>
              </div>
              <input
                type="range"
                min={0}
                max={40}
                step={1}
                data-testid="appearance-glass-blur"
                value={appearance.glassBlurPx}
                onChange={(e) =>
                  previewAndDebounceAppearance({
                    themePreset: "custom",
                    glassBlurPx: Number(e.target.value),
                  })
                }
                className="w-full accent-primary"
              />
            </label>

            <label className="space-y-1.5 text-xs">
              <div className="flex items-center justify-between">
                <span className="font-medium text-foreground">
                  {t("settings.appearance.wallpaperDim")}
                </span>
                <span className="tabular-nums text-muted-foreground">
                  {Math.round(appearance.wallpaperDim * 100)}%
                </span>
              </div>
              <input
                type="range"
                min={0}
                max={0.75}
                step={0.01}
                data-testid="appearance-wallpaper-dim"
                value={appearance.wallpaperDim}
                onChange={(e) =>
                  previewAndDebounceAppearance({
                    themePreset: "custom",
                    wallpaperDim: Number(e.target.value),
                  })
                }
                className="w-full accent-primary"
              />
            </label>
          </div>

          {showAdvancedGlass && (
            <div
              data-testid="appearance-advanced-panel"
              className="ks-glass-surface grid gap-4 rounded-2xl border p-4 sm:grid-cols-3"
            >
              <label className="space-y-1.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-medium text-foreground">
                    {t("settings.appearance.glassSaturatePct")}
                  </span>
                  <span className="tabular-nums text-muted-foreground">
                    {Math.round(appearance.glassSaturatePct)}%
                  </span>
                </div>
                <input
                  type="range"
                  min={100}
                  max={220}
                  step={5}
                  data-testid="appearance-glass-saturate"
                  value={appearance.glassSaturatePct}
                  onChange={(e) =>
                    previewAndDebounceAppearance({
                      themePreset: "custom",
                      glassSaturatePct: Number(e.target.value),
                    })
                  }
                  className="w-full accent-primary"
                />
              </label>

              <label className="space-y-1.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="font-medium text-foreground">
                    {t("settings.appearance.wallpaperBlurPx")}
                  </span>
                  <span className="tabular-nums text-muted-foreground">
                    {Math.round(appearance.wallpaperBlurPx)} px
                  </span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={24}
                  step={1}
                  data-testid="appearance-wallpaper-blur"
                  value={appearance.wallpaperBlurPx}
                  onChange={(e) =>
                    previewAndDebounceAppearance({
                      themePreset: "custom",
                      wallpaperBlurPx: Number(e.target.value),
                    })
                  }
                  className="w-full accent-primary"
                />
              </label>

              <div className="space-y-1.5 text-xs">
                <div className="flex items-center justify-between">
                  <span className="flex items-center gap-1.5 font-medium text-foreground">
                    <Palette className="size-3.5 text-primary" />
                    {t("settings.appearance.accentColor")}
                  </span>
                  {appearance.accentColor && (
                    <button
                      type="button"
                      data-testid="appearance-accent-clear"
                      onClick={() => commitAppearanceImmediate({ accentColor: null })}
                      className="text-[11px] text-primary hover:underline"
                    >
                      {t("settings.general.clearBinary")}
                    </button>
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {ACCENT_SWATCHES.map((hex) => {
                    const selected = appearance.accentColor?.toLowerCase() === hex;
                    return (
                      <button
                        key={hex}
                        type="button"
                        aria-label={hex}
                        onClick={() =>
                          commitAppearanceImmediate({ themePreset: "custom", accentColor: hex })
                        }
                        className={cn(
                          "size-6 rounded-full border-2 transition-transform hover:scale-110",
                          selected ? "scale-110 border-foreground" : "border-white/50",
                        )}
                        style={{ backgroundColor: hex }}
                      />
                    );
                  })}
                  <input
                    type="color"
                    aria-label={t("settings.appearance.accentColor")}
                    data-testid="appearance-accent-picker"
                    value={appearance.accentColor ?? "#4f46e5"}
                    onChange={(e) =>
                      previewAndDebounceAppearance({
                        themePreset: "custom",
                        accentColor: e.target.value,
                      })
                    }
                    className="h-7 w-9 cursor-pointer rounded border border-border bg-transparent p-0.5"
                  />
                </div>
              </div>
            </div>
          )}

          <div className="grid gap-3 border-t border-border/60 pt-3 sm:grid-cols-2">
            <label
              htmlFor={highContrastId}
              className="ks-glass-surface flex cursor-pointer items-start gap-2.5 rounded-xl border p-3"
            >
              <input
                id={highContrastId}
                type="checkbox"
                data-testid="appearance-high-contrast"
                checked={appearance.highContrastText}
                onChange={(e) =>
                  commitAppearanceImmediate({ highContrastText: e.target.checked })
                }
                className="mt-0.5 size-4 accent-primary"
              />
              <div className="space-y-0.5">
                <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                  <ShieldCheck className="size-3.5 text-primary" />
                  {t("settings.appearance.highContrastText")}
                </div>
                <p className="text-[11px] text-muted-foreground">
                  {t("settings.appearance.highContrastTextDesc")}
                </p>
              </div>
            </label>

            <label
              htmlFor={reducedTransId}
              className="ks-glass-surface flex cursor-pointer items-start gap-2.5 rounded-xl border p-3"
            >
              <input
                id={reducedTransId}
                type="checkbox"
                data-testid="appearance-reduced-transparency"
                checked={appearance.reducedTransparency}
                onChange={(e) =>
                  commitAppearanceImmediate({ reducedTransparency: e.target.checked })
                }
                className="mt-0.5 size-4 accent-primary"
              />
              <div className="space-y-0.5">
                <div className="text-xs font-medium text-foreground">
                  {t("settings.appearance.reducedTransparency")}
                </div>
                <p className="text-[11px] text-muted-foreground">
                  {t("settings.appearance.reducedTransparencyDesc")}
                </p>
              </div>
            </label>
          </div>
        </CardContent>
      </Card>

      <ConfirmModal
        isOpen={Boolean(confirmDeleteWallpaper)}
        title={t("common.delete")}
        description={
          confirmDeleteWallpaper
            ? `${t("common.delete")} · ${confirmDeleteWallpaper.name}`
            : ""
        }
        isPending={isDeletingWallpaper}
        onCancel={() => setConfirmDeleteWallpaper(null)}
        onConfirm={() => {
          if (confirmDeleteWallpaper) {
            void handleDeleteWallpaper(confirmDeleteWallpaper.id);
          }
        }}
      />
    </div>
  );
}
