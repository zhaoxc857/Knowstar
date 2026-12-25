import { useEffect, useRef, useState } from "react";
import {
  Check,
  Eye,
  ExternalLink,
  Laptop,
  LayoutGrid,
  Moon,
  PanelTop,
  Sparkles,
  Sun,
  Zap,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { useWallpaperPowerSave } from "@/app/AppearanceProvider";
import {
  APPEARANCE_DEBOUNCE_MS,
  BUILTIN_WALLPAPERS,
  reconcileIncompatiblePresetPatch,
  THEME_PRESETS,
  useAppearance,
} from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import type { Theme, ThemePresetId } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import {
  setChromeLayout,
  setWidgetStyle,
  toggleZenPeek,
  useUiStyleStore,
} from "@/stores/uiStyleStore";

export function QuickAppearancePopover() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { settings, update: updateSettings, resolvedTheme } = useSettings();
  const { appearance, wallpapers, updateAppearance, applyThemePreset } = useAppearance();
  const uiStyle = useUiStyleStore();
  const isWallpaperPaused = useWallpaperPowerSave(Boolean(appearance.reducedTransparency));
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;

    const handleMouseDown = (event: MouseEvent) => {
      if (
        containerRef.current &&
        !containerRef.current.contains(event.target as Node)
      ) {
        setOpen(false);
      }
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpen(false);
      }
    };

    document.addEventListener("mousedown", handleMouseDown);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handleMouseDown);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [open]);

  const activePolarity: Theme = settings?.theme ?? "system";

  const handleSelectPolarity = (nextTheme: Theme) => {
    updateSettings({ theme: nextTheme });
    const targetPolarity =
      nextTheme === "system" ? resolvedTheme : nextTheme;
    const patch = reconcileIncompatiblePresetPatch(appearance, targetPolarity);
    if (patch) {
      updateAppearance(patch);
    }
  };

  const handleSelectPreset = (presetId: ThemePresetId) => {
    applyThemePreset(presetId, (polarity) => {
      updateSettings({ theme: polarity });
    });
  };

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        data-testid="quick-appearance-trigger"
        aria-label={t("quickAppearance.triggerLabel")}
        title={t("quickAppearance.triggerLabel")}
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen((prev) => !prev)}
        className={cn(
          "ks-glass-surface inline-flex h-8 items-center gap-1.5 rounded-full border px-3 text-xs font-medium text-foreground transition-all hover:bg-accent/65",
          open && "ring-2 ring-ring/50",
        )}
      >
        <Sparkles className="size-3.5 text-primary" />
        <span className="hidden @min-[760px]/workspace:inline">{t("quickAppearance.triggerLabel")}</span>
        <span className="hidden max-w-28 truncate text-[11px] text-muted-foreground @min-[1020px]/workspace:inline">
          · {t(`settings.appearance.presets.${appearance.themePreset}.title`)}
        </span>
      </button>

      {open && (
        <div
          role="dialog"
          aria-label={t("quickAppearance.title")}
          data-testid="quick-appearance-popover"
          className="ks-glass-dense ks-scroll-stable absolute right-0 z-50 mt-2 max-h-[calc(100vh-4.5rem)] w-80 space-y-3.5 overflow-y-auto rounded-2xl border p-4 text-xs"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm font-semibold text-foreground">
              {t("quickAppearance.title")}
            </span>
            <span
              data-testid="quick-power-save-badge"
              className={cn(
                "inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium",
                isWallpaperPaused
                  ? "border-amber-500/35 bg-amber-500/12 text-amber-600 dark:text-amber-400"
                  : "border-emerald-500/35 bg-emerald-500/12 text-emerald-600 dark:text-emerald-400",
              )}
            >
              <Zap className="size-2.5" />
              {isWallpaperPaused
                ? t("settings.appearance.powerSavePaused")
                : t("settings.appearance.powerSaveActive")}
            </span>
          </div>

          {/* 1. Light / Dark / System Polarity Segmented Switcher */}
          <div className="space-y-1.5">
            <div className="text-[11px] font-medium text-muted-foreground">
              {t("quickAppearance.polarityLabel")}
            </div>
            <div className="ks-glass-surface grid grid-cols-3 gap-1 rounded-xl border p-1">
              {(
                [
                  { id: "light", icon: Sun, labelKey: "quickAppearance.polarityLight" },
                  { id: "dark", icon: Moon, labelKey: "quickAppearance.polarityDark" },
                  { id: "system", icon: Laptop, labelKey: "quickAppearance.polaritySystem" },
                ] as const
              ).map(({ id, icon: Icon, labelKey }) => {
                const selected = activePolarity === id;
                return (
                  <button
                    key={id}
                    type="button"
                    data-testid={`quick-theme-polarity-${id}`}
                    aria-pressed={selected}
                    disabled={!settings}
                    onClick={() => handleSelectPolarity(id)}
                    className={cn(
                      "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] font-medium transition-all",
                      selected
                        ? "ks-glass-pill border text-foreground"
                        : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    <Icon className="size-3.5" />
                    <span>{t(labelKey)}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* 2. 7 Preset Mini-Swatches */}
          <div className="space-y-1.5">
            <div className="text-[11px] font-medium text-muted-foreground">
              {t("quickAppearance.presetsLabel")}
            </div>
            <div className="grid grid-cols-2 gap-1.5">
              {THEME_PRESETS.map((preset) => {
                const active = appearance.themePreset === preset.id;
                const wp = BUILTIN_WALLPAPERS.find((w) => w.id === preset.wallpaperId);
                return (
                  <button
                    key={preset.id}
                    type="button"
                    data-testid={`quick-preset-${preset.id}`}
                    aria-pressed={active}
                    onClick={() => handleSelectPreset(preset.id)}
                    className={cn(
                      "flex items-center gap-2 rounded-xl border px-2.5 py-1.5 text-left transition-all",
                      active
                        ? "ks-glass-pill border-primary ring-1 ring-primary/40"
                        : "ks-glass-surface hover:bg-accent/55",
                    )}
                  >
                    <span
                      className="size-4 shrink-0 rounded-full border border-white/40 shadow-2xs"
                      style={{
                        background:
                          wp?.previewGradient ??
                          "linear-gradient(135deg, #6366f1 0%, #0ea5e9 100%)",
                      }}
                    />
                    <span className="min-w-0 flex-1 truncate text-[11px] font-medium text-foreground">
                      {t(`settings.appearance.presets.${preset.id}.title`)}
                    </span>
                    {active && <Check className="size-3 shrink-0 text-primary" />}
                  </button>
                );
              })}
            </div>
          </div>

          {/* 2.5 Chrome Layout, Widget Style & Zen Peek */}
          <div className="space-y-2 border-t border-border/60 pt-2.5">
            <div className="space-y-1">
              <div className="text-[11px] font-medium text-muted-foreground">
                {t("quickAppearance.chromeLayoutLabel")}
              </div>
              <div className="ks-glass-surface grid grid-cols-2 gap-1 rounded-xl border p-1">
                <button
                  type="button"
                  data-testid="quick-chrome-docked"
                  aria-pressed={uiStyle.chromeLayout === "docked"}
                  onClick={() => setChromeLayout("docked")}
                  className={cn(
                    "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] font-medium transition-all",
                    uiStyle.chromeLayout === "docked"
                      ? "ks-glass-pill border text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <PanelTop className="size-3.5" />
                  <span>{t("quickAppearance.chromeDocked")}</span>
                </button>
                <button
                  type="button"
                  data-testid="quick-chrome-floating"
                  aria-pressed={uiStyle.chromeLayout === "floating"}
                  onClick={() => setChromeLayout("floating")}
                  className={cn(
                    "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] font-medium transition-all",
                    uiStyle.chromeLayout === "floating"
                      ? "ks-glass-pill border text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <Sparkles className="size-3.5" />
                  <span>{t("quickAppearance.chromeFloating")}</span>
                </button>
              </div>
            </div>

            <div className="space-y-1">
              <div className="text-[11px] font-medium text-muted-foreground">
                {t("quickAppearance.widgetStyleLabel")}
              </div>
              <div className="ks-glass-surface grid grid-cols-2 gap-1 rounded-xl border p-1">
                <button
                  type="button"
                  data-testid="quick-widget-bento"
                  aria-pressed={uiStyle.widgetStyle === "bento"}
                  onClick={() => setWidgetStyle("bento")}
                  className={cn(
                    "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] font-medium transition-all",
                    uiStyle.widgetStyle === "bento"
                      ? "ks-glass-pill border text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <LayoutGrid className="size-3.5" />
                  <span>{t("quickAppearance.widgetBento")}</span>
                </button>
                <button
                  type="button"
                  data-testid="quick-widget-classic"
                  aria-pressed={uiStyle.widgetStyle === "classic"}
                  onClick={() => setWidgetStyle("classic")}
                  className={cn(
                    "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11px] font-medium transition-all",
                    uiStyle.widgetStyle === "classic"
                      ? "ks-glass-pill border text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <PanelTop className="size-3.5" />
                  <span>{t("quickAppearance.widgetClassic")}</span>
                </button>
              </div>
            </div>

            <button
              type="button"
              data-testid="quick-zen-peek-btn"
              aria-pressed={uiStyle.zenPeek}
              onClick={() => {
                toggleZenPeek();
                setOpen(false);
              }}
              className={cn(
                "flex w-full items-center justify-center gap-1.5 rounded-xl border px-3 py-1.5 text-[11px] font-medium transition-colors",
                uiStyle.zenPeek
                  ? "ks-glass-pill border-primary text-primary"
                  : "ks-glass-surface text-foreground hover:bg-accent/60",
              )}
            >
              <Eye className="size-3.5 text-primary" />
              <span>
                {uiStyle.zenPeek
                  ? t("quickAppearance.zenPeekExit")
                  : t("quickAppearance.zenPeekBtn")}
              </span>
            </button>
          </div>

          {/* 3. Live Glass Opacity / Blur / Dim Sliders */}
          <div className="space-y-2.5 border-t border-border/60 pt-2.5">
            <label className="block space-y-1">
              <div className="flex items-center justify-between text-[11px]">
                <span className="font-medium text-foreground">
                  {t("quickAppearance.opacityLabel")}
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
                data-testid="quick-glass-opacity"
                value={appearance.glassOpacity}
                onChange={(e) =>
                  updateAppearance(
                    {
                      themePreset: "custom",
                      glassOpacity: Number(e.target.value),
                    },
                    { debounceMs: APPEARANCE_DEBOUNCE_MS },
                  )
                }
                className="w-full accent-primary"
              />
            </label>

            <label className="block space-y-1">
              <div className="flex items-center justify-between text-[11px]">
                <span className="font-medium text-foreground">
                  {t("quickAppearance.blurLabel")}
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
                data-testid="quick-glass-blur"
                value={appearance.glassBlurPx}
                onChange={(e) =>
                  updateAppearance(
                    {
                      themePreset: "custom",
                      glassBlurPx: Number(e.target.value),
                    },
                    { debounceMs: APPEARANCE_DEBOUNCE_MS },
                  )
                }
                className="w-full accent-primary"
              />
            </label>

            <label className="block space-y-1">
              <div className="flex items-center justify-between text-[11px]">
                <span className="font-medium text-foreground">
                  {t("quickAppearance.dimLabel")}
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
                data-testid="quick-wallpaper-dim"
                value={appearance.wallpaperDim}
                onChange={(e) =>
                  updateAppearance(
                    {
                      themePreset: "custom",
                      wallpaperDim: Number(e.target.value),
                    },
                    { debounceMs: APPEARANCE_DEBOUNCE_MS },
                  )
                }
                className="w-full accent-primary"
              />
            </label>
          </div>

          {/* 4. Quick Wallpaper Strip & Deep Link */}
          <div className="space-y-2 border-t border-border/60 pt-2.5">
            <div className="flex items-center gap-1.5 overflow-x-auto overflow-y-hidden px-0.5 py-1">
              {BUILTIN_WALLPAPERS.map((wp) => {
                const selected =
                  appearance.wallpaperKind === "builtin" &&
                  appearance.wallpaperId === wp.id;
                return (
                  <button
                    key={wp.id}
                    type="button"
                    data-testid={`quick-wallpaper-${wp.id}`}
                    aria-label={t(`settings.appearance.wallpapers.${wp.id}`)}
                    aria-pressed={selected}
                    onClick={() =>
                      updateAppearance({
                        themePreset: "custom",
                        wallpaperKind: "builtin",
                        wallpaperId: wp.id,
                      })
                    }
                    className={cn(
                      "size-7 shrink-0 rounded-lg border transition-transform hover:scale-105",
                      selected
                        ? "border-primary ring-2 ring-primary/50"
                        : "border-white/35",
                    )}
                    style={{ background: wp.previewGradient }}
                  />
                );
              })}
              {wallpapers.slice(0, 3).map((wp) => {
                const selected =
                  appearance.wallpaperKind === "local" &&
                  appearance.wallpaperId === wp.id;
                return (
                  <button
                    key={wp.id}
                    type="button"
                    data-testid={`quick-wallpaper-local-${wp.id}`}
                    aria-pressed={selected}
                    onClick={() =>
                      updateAppearance({
                        themePreset: "custom",
                        wallpaperKind: "local",
                        wallpaperId: wp.id,
                      })
                    }
                    className={cn(
                      "ks-glass-surface h-7 max-w-20 shrink-0 truncate rounded-lg border px-2 text-[10px] font-medium",
                      selected && "border-primary text-primary ring-1 ring-primary/40",
                    )}
                  >
                    {wp.name}
                  </button>
                );
              })}
            </div>

            <button
              type="button"
              data-testid="quick-appearance-more-link"
              onClick={() => {
                setOpen(false);
                navigate("/settings?tab=appearance");
              }}
              className="ks-glass-surface flex w-full items-center justify-between rounded-xl border px-3 py-2 text-[11px] font-medium text-primary transition-colors hover:bg-accent/60"
            >
              <span>{t("quickAppearance.moreSettings")}</span>
              <ExternalLink className="size-3.5 shrink-0" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
