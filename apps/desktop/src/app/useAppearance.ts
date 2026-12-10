import { useCallback, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  api,
  type AppearanceSettings,
  type ThemePresetId,
  type WallpaperRecord,
  type WorkshopItemType,
  type WorkshopWallpaperItem,
} from "@/lib/ipc";

export const APPEARANCE_KEY = ["appearance"] as const;
export const WALLPAPERS_KEY = ["wallpapers"] as const;
export const WORKSHOP_SCAN_KEY = ["wallpaperEngineScan"] as const;

export const DEFAULT_APPEARANCE: AppearanceSettings = {
  themePreset: "ios26-frost",
  wallpaperKind: "builtin",
  wallpaperId: "aurora-indigo",
  wallpaperFit: "cover",
  glassOpacity: 0.72,
  glassBlurPx: 20,
  glassSaturatePct: 160,
  wallpaperDim: 0.22,
  wallpaperBlurPx: 0,
  accentColor: null,
  highContrastText: true,
  reducedTransparency: false,
};

export interface BuiltinWallpaperDef {
  id: string;
  cssClass: string;
  previewGradient: string;
  animated: boolean;
}

export const BUILTIN_WALLPAPERS: readonly BuiltinWallpaperDef[] = [
  {
    id: "aurora-indigo",
    cssClass: "ks-wallpaper-aurora-indigo",
    previewGradient: "linear-gradient(135deg, #4338ca 0%, #6366f1 45%, #0ea5e9 100%)",
    animated: true,
  },
  {
    id: "midnight-cosmos",
    cssClass: "ks-wallpaper-midnight-cosmos",
    previewGradient: "linear-gradient(135deg, #090d1f 0%, #312e81 55%, #0e7490 100%)",
    animated: true,
  },
  {
    id: "warm-sand",
    cssClass: "ks-wallpaper-warm-sand",
    previewGradient: "linear-gradient(135deg, #fef3c7 0%, #fde68a 45%, #fed7aa 100%)",
    animated: true,
  },
  {
    id: "ocean-mist",
    cssClass: "ks-wallpaper-ocean-mist",
    previewGradient: "linear-gradient(135deg, #06b6d4 0%, #3b82f6 55%, #14b8a6 100%)",
    animated: true,
  },
  {
    id: "nebula-violet",
    cssClass: "ks-wallpaper-nebula-violet",
    previewGradient: "linear-gradient(135deg, #2e1065 0%, #7e22ce 48%, #db2777 100%)",
    animated: true,
  },
  {
    id: "minimal-slate",
    cssClass: "ks-wallpaper-minimal-slate",
    previewGradient: "linear-gradient(135deg, #cbd5e1 0%, #94a3b8 55%, #64748b 100%)",
    animated: false,
  },
] as const;

export interface ThemePresetDef {
  id: ThemePresetId;
  fixedPolarity: "light" | "dark" | null;
  wallpaperId: string;
  glassOpacity: number;
  glassBlurPx: number;
  glassSaturatePct: number;
  wallpaperDim: number;
  wallpaperBlurPx: number;
}

export const THEME_PRESETS: readonly ThemePresetDef[] = [
  {
    id: "ios26-frost",
    fixedPolarity: null,
    wallpaperId: "aurora-indigo",
    glassOpacity: 0.72,
    glassBlurPx: 20,
    glassSaturatePct: 165,
    wallpaperDim: 0.2,
    wallpaperBlurPx: 0,
  },
  {
    id: "midnight-aurora",
    fixedPolarity: "dark",
    wallpaperId: "midnight-cosmos",
    glassOpacity: 0.66,
    glassBlurPx: 24,
    glassSaturatePct: 180,
    wallpaperDim: 0.18,
    wallpaperBlurPx: 0,
  },
  {
    id: "warm-parchment",
    fixedPolarity: "light",
    wallpaperId: "warm-sand",
    glassOpacity: 0.8,
    glassBlurPx: 16,
    glassSaturatePct: 140,
    wallpaperDim: 0.12,
    wallpaperBlurPx: 0,
  },
  {
    id: "ocean-glass",
    fixedPolarity: null,
    wallpaperId: "ocean-mist",
    glassOpacity: 0.68,
    glassBlurPx: 22,
    glassSaturatePct: 170,
    wallpaperDim: 0.2,
    wallpaperBlurPx: 0,
  },
  {
    id: "nebula-amethyst",
    fixedPolarity: "dark",
    wallpaperId: "nebula-violet",
    glassOpacity: 0.65,
    glassBlurPx: 26,
    glassSaturatePct: 185,
    wallpaperDim: 0.2,
    wallpaperBlurPx: 0,
  },
  {
    id: "pure-minimal",
    fixedPolarity: null,
    wallpaperId: "minimal-slate",
    glassOpacity: 0.86,
    glassBlurPx: 14,
    glassSaturatePct: 125,
    wallpaperDim: 0.1,
    wallpaperBlurPx: 0,
  },
  {
    id: "custom",
    fixedPolarity: null,
    wallpaperId: "aurora-indigo",
    glassOpacity: 0.72,
    glassBlurPx: 20,
    glassSaturatePct: 160,
    wallpaperDim: 0.22,
    wallpaperBlurPx: 0,
  },
] as const;

export function getPresetDef(id: ThemePresetId): ThemePresetDef {
  return THEME_PRESETS.find((p) => p.id === id) ?? THEME_PRESETS[0];
}

export function isPresetIncompatibleWithTheme(
  preset: ThemePresetId,
  themePolarity: "light" | "dark",
): boolean {
  const def = getPresetDef(preset);
  return def.fixedPolarity !== null && def.fixedPolarity !== themePolarity;
}

export function isVideoWallpaperRecord(record: WallpaperRecord | null | undefined): boolean {
  if (!record) return false;
  return record.mediaKind === "video" || record.mime.toLowerCase().startsWith("video/");
}

export function resolveWorkshopItemType(item: WorkshopWallpaperItem): WorkshopItemType {
  const raw = (item.itemType ?? item.workshopType ?? item.type ?? "video").toLowerCase();
  if (raw === "scene") return "scene";
  if (raw === "web") return "web";
  return "video";
}

function clamp(value: number, min: number, max: number, fallback: number): number {
  if (!Number.isFinite(value)) return fallback;
  return Math.min(Math.max(value, min), max);
}

export function applyAppearanceToDocument(appearance: AppearanceSettings): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  const reduced = Boolean(appearance.reducedTransparency);
  const clampedOpacity = clamp(appearance.glassOpacity, 0.35, 0.96, 0.72);
  const chromeAlpha = reduced ? 0.96 : clampedOpacity;
  const surfaceAlpha = reduced ? 0.97 : clamp(clampedOpacity + 0.08, 0.48, 0.96, 0.8);
  const denseAlpha = reduced
    ? 0.99
    : Math.max(Math.min(clampedOpacity + 0.14, 0.97), 0.82);
  const blurPx = reduced ? 0 : clamp(appearance.glassBlurPx, 0, 40, 20);
  const satPct = reduced ? 100 : clamp(appearance.glassSaturatePct, 100, 220, 160);
  const dim = clamp(appearance.wallpaperDim, 0, 0.75, 0.22);
  const wpBlur = clamp(appearance.wallpaperBlurPx, 0, 24, 0);

  root.style.setProperty("--ks-glass-chrome-alpha", chromeAlpha.toFixed(2));
  root.style.setProperty("--ks-glass-surface-alpha", surfaceAlpha.toFixed(2));
  root.style.setProperty("--ks-glass-dense-alpha", denseAlpha.toFixed(2));
  root.style.setProperty("--ks-glass-blur", `${blurPx}px`);
  root.style.setProperty("--ks-glass-saturate", `${satPct}%`);
  root.style.setProperty("--ks-wallpaper-dim", dim.toFixed(2));
  root.style.setProperty("--ks-wallpaper-blur", `${wpBlur}px`);

  const accent = appearance.accentColor?.trim();
  if (accent && /^#[0-9a-fA-F]{6}$/.test(accent)) {
    root.style.setProperty("--primary", accent);
    root.style.setProperty("--ring", accent);
  } else {
    root.style.removeProperty("--primary");
    root.style.removeProperty("--ring");
  }

  root.dataset.themePreset = appearance.themePreset;
  root.dataset.highContrast = appearance.highContrastText ? "true" : "false";
  root.dataset.reducedTransparency = reduced ? "true" : "false";
}

export function useAppearance() {
  const qc = useQueryClient();
  const pendingMutationsRef = useRef(0);

  const query = useQuery({
    queryKey: APPEARANCE_KEY,
    queryFn: async () => (await api.appearanceGet()) ?? DEFAULT_APPEARANCE,
  });

  const wallpapersQuery = useQuery({
    queryKey: WALLPAPERS_KEY,
    queryFn: async () => (await api.wallpaperList()) ?? [],
  });

  const mutation = useMutation({
    mutationFn: async (next: AppearanceSettings) =>
      (await api.appearanceSet(next)) ?? next,
    onMutate: async (next) => {
      pendingMutationsRef.current += 1;
      await qc.cancelQueries({ queryKey: APPEARANCE_KEY });
      qc.setQueryData(APPEARANCE_KEY, next);
      applyAppearanceToDocument(next);
    },
    onSuccess: (saved) => {
      if (saved) {
        qc.setQueryData(APPEARANCE_KEY, saved);
        applyAppearanceToDocument(saved);
      }
    },
    onSettled: () => {
      pendingMutationsRef.current = Math.max(0, pendingMutationsRef.current - 1);
      if (pendingMutationsRef.current === 0) {
        void qc.invalidateQueries({ queryKey: APPEARANCE_KEY });
      }
    },
  });

  const importWallpaperMutation = useMutation({
    mutationFn: (path: string) => api.wallpaperImport(path),
    onSuccess: async (record) => {
      if (record) {
        qc.setQueryData<WallpaperRecord[]>(WALLPAPERS_KEY, (prev) => [
          record,
          ...(prev ?? []).filter((w) => w.id !== record.id),
        ]);
      }
      await qc.invalidateQueries({ queryKey: WALLPAPERS_KEY });
    },
  });

  const deleteWallpaperMutation = useMutation({
    mutationFn: (id: string) => api.wallpaperDelete(id),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: WALLPAPERS_KEY }),
        qc.invalidateQueries({ queryKey: APPEARANCE_KEY }),
      ]);
    },
  });

  const appearance = query.data ?? DEFAULT_APPEARANCE;
  const wallpapers = wallpapersQuery.data ?? [];

  const updateAppearance = useCallback(
    (patch: Partial<AppearanceSettings> | ((prev: AppearanceSettings) => AppearanceSettings)) => {
      const base = qc.getQueryData<AppearanceSettings>(APPEARANCE_KEY) ?? appearance;
      const next = typeof patch === "function" ? patch(base) : { ...base, ...patch };
      qc.setQueryData(APPEARANCE_KEY, next);
      applyAppearanceToDocument(next);
      mutation.mutate(next);
      return next;
    },
    [appearance, mutation, qc],
  );

  const applyThemePreset = useCallback(
    (presetId: ThemePresetId, onPolaritySync?: (polarity: "light" | "dark") => void) => {
      const def = getPresetDef(presetId);
      if (presetId === "custom") {
        return updateAppearance({ themePreset: "custom" });
      }
      const next = updateAppearance({
        themePreset: presetId,
        wallpaperKind: "builtin",
        wallpaperId: def.wallpaperId,
        glassOpacity: def.glassOpacity,
        glassBlurPx: def.glassBlurPx,
        glassSaturatePct: def.glassSaturatePct,
        wallpaperDim: def.wallpaperDim,
        wallpaperBlurPx: def.wallpaperBlurPx,
      });
      if (def.fixedPolarity && onPolaritySync) {
        onPolaritySync(def.fixedPolarity);
      }
      return next;
    },
    [updateAppearance],
  );

  const resetAppearance = useCallback(() => {
    return updateAppearance(DEFAULT_APPEARANCE);
  }, [updateAppearance]);

  return {
    appearance,
    wallpapers,
    isLoading: query.isLoading,
    error: query.error,
    isSaving: mutation.isPending,
    isImportingWallpaper: importWallpaperMutation.isPending,
    isDeletingWallpaper: deleteWallpaperMutation.isPending,
    updateAppearance,
    applyThemePreset,
    resetAppearance,
    importWallpaper: importWallpaperMutation.mutateAsync,
    deleteWallpaper: deleteWallpaperMutation.mutateAsync,
  } as const;
}
