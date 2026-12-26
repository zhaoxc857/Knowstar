import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  applyAppearanceToDocument,
  BUILTIN_WALLPAPERS,
  isSystemReducedTransparencyPreferred,
  isVideoWallpaperRecord,
  reconcileIncompatiblePresetPatch,
  useAppearance,
  WORKSHOP_SCAN_KEY,
} from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { api, getKsMediaUrl } from "@/lib/ipc";
import { cn } from "@/lib/utils";

function revokeObjectUrlSafely(url: string | null) {
  if (url && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    URL.revokeObjectURL(url);
  }
}

export function useWallpaperPowerSave(reducedTransparency: boolean): boolean {
  const [isDocumentHidden, setIsDocumentHidden] = useState<boolean>(() =>
    typeof document !== "undefined" ? Boolean(document.hidden) : false,
  );
  const [isWindowBlurred, setIsWindowBlurred] = useState<boolean>(false);
  const [systemReducedTransparency, setSystemReducedTransparency] = useState<boolean>(() =>
    isSystemReducedTransparencyPreferred(),
  );

  useEffect(() => {
    if (typeof document === "undefined" || typeof window === "undefined") return;

    const handleVisibilityChange = () => {
      setIsDocumentHidden(Boolean(document.hidden));
    };
    const handleWindowBlur = () => {
      setIsWindowBlurred(true);
    };
    const handleWindowFocus = () => {
      setIsWindowBlurred(false);
    };

    const reducedMq =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-transparency: reduce)")
        : null;
    const handleReducedChange = () => {
      setSystemReducedTransparency(Boolean(reducedMq?.matches));
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);
    window.addEventListener("blur", handleWindowBlur);
    window.addEventListener("focus", handleWindowFocus);
    reducedMq?.addEventListener?.("change", handleReducedChange);

    return () => {
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      window.removeEventListener("blur", handleWindowBlur);
      window.removeEventListener("focus", handleWindowFocus);
      reducedMq?.removeEventListener?.("change", handleReducedChange);
    };
  }, []);

  const isPaused = Boolean(
    reducedTransparency || systemReducedTransparency || isDocumentHidden || isWindowBlurred,
  );

  useEffect(() => {
    if (typeof document !== "undefined") {
      document.documentElement.dataset.wallpaperPaused = isPaused ? "true" : "false";
    }
  }, [isPaused]);

  return isPaused;
}

export function AppearanceProvider() {
  const { settings, isLoading: isSettingsLoading, resolvedTheme } = useSettings();
  const {
    appearance,
    wallpapers,
    isLoading: isAppearanceLoading,
    updateAppearance,
  } = useAppearance();
  const isWallpaperPaused = useWallpaperPowerSave(Boolean(appearance.reducedTransparency));
  const [localBlobUrl, setLocalBlobUrl] = useState<string | null>(null);
  const [failedWorkshopVideoId, setFailedWorkshopVideoId] = useState<string | null>(null);
  const activeBlobUrlRef = useRef<string | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);

  useEffect(() => {
    applyAppearanceToDocument(appearance);
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const mq = window.matchMedia("(prefers-reduced-transparency: reduce)");
    const onMqChange = () => applyAppearanceToDocument(appearance);
    mq?.addEventListener?.("change", onMqChange);
    return () => {
      mq?.removeEventListener?.("change", onMqChange);
    };
  }, [appearance]);

  useEffect(() => {
    if (isSettingsLoading || isAppearanceLoading || !settings) return;
    const effectivePolarity = settings.theme === "system" ? resolvedTheme : settings.theme;
    const patch = reconcileIncompatiblePresetPatch(appearance, effectivePolarity);
    if (patch) {
      updateAppearance(patch);
    }
  }, [
    appearance,
    isAppearanceLoading,
    isSettingsLoading,
    resolvedTheme,
    settings,
    updateAppearance,
  ]);

  const localWallpaperId =
    appearance.wallpaperKind === "local" ? appearance.wallpaperId : null;
  const localRecord = localWallpaperId
    ? wallpapers.find((w) => w.id === localWallpaperId) ?? null
    : null;
  const isLocalVideo = isVideoWallpaperRecord(localRecord);
  const localMime = localRecord?.mime ?? "image/png";

  const workshopWallpaperId =
    appearance.wallpaperKind === "workshop" ? appearance.wallpaperId : null;
  const customWorkshopDir = appearance.workshopCustomDir ?? null;

  const workshopScanQuery = useQuery({
    queryKey: [...WORKSHOP_SCAN_KEY, customWorkshopDir],
    queryFn: async () =>
      (await api.wallpaperEngineScan(customWorkshopDir)) ?? {
        detectedDirs: [],
        items: [],
      },
    enabled: appearance.wallpaperKind === "workshop" && Boolean(workshopWallpaperId),
  });

  const activeWorkshopItem = workshopWallpaperId
    ? workshopScanQuery.data?.items.find((item) => item.id === workshopWallpaperId) ?? null
    : null;

  // Raster local image wallpapers use wallpaperReadBytes -> ObjectURL for full backward compatibility
  useEffect(() => {
    let cancelled = false;

    if (!localWallpaperId || isLocalVideo) {
      if (activeBlobUrlRef.current) {
        revokeObjectUrlSafely(activeBlobUrlRef.current);
        activeBlobUrlRef.current = null;
      }
      setLocalBlobUrl(null);
      return;
    }

    if (typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
      return;
    }

    void api
      .wallpaperReadBytes(localWallpaperId)
      .then((bytes) => {
        if (cancelled || !bytes || bytes.length === 0) return;
        const blob = new Blob([new Uint8Array(bytes)], { type: localMime });
        const nextUrl = URL.createObjectURL(blob);
        if (cancelled) {
          revokeObjectUrlSafely(nextUrl);
          return;
        }
        const prev = activeBlobUrlRef.current;
        activeBlobUrlRef.current = nextUrl;
        setLocalBlobUrl(nextUrl);
        if (prev && prev !== nextUrl) {
          revokeObjectUrlSafely(prev);
        }
      })
      .catch(() => {
        if (!cancelled) {
          if (activeBlobUrlRef.current) {
            revokeObjectUrlSafely(activeBlobUrlRef.current);
            activeBlobUrlRef.current = null;
          }
          setLocalBlobUrl(null);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [isLocalVideo, localMime, localWallpaperId]);

  useEffect(() => {
    return () => {
      if (activeBlobUrlRef.current) {
        revokeObjectUrlSafely(activeBlobUrlRef.current);
        activeBlobUrlRef.current = null;
      }
    };
  }, []);

  const isWorkshopAmbientFallback =
    Boolean(workshopWallpaperId) &&
    (activeWorkshopItem?.playbackMode === "preview_ambient_fallback" ||
      failedWorkshopVideoId === workshopWallpaperId);

  const activeVideoSrc =
    appearance.wallpaperKind === "local" && localWallpaperId && isLocalVideo
      ? getKsMediaUrl("local", localWallpaperId, "media")
      : appearance.wallpaperKind === "workshop" &&
          workshopWallpaperId &&
          !isWorkshopAmbientFallback
        ? getKsMediaUrl("workshop", workshopWallpaperId, "media")
        : null;

  const activeVideoPoster =
    appearance.wallpaperKind === "workshop" && workshopWallpaperId
      ? getKsMediaUrl("workshop", workshopWallpaperId, "preview")
      : undefined;

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !activeVideoSrc) return;

    const rate = appearance.wallpaperPlaybackRate;
    if (typeof rate === "number" && Number.isFinite(rate)) {
      video.playbackRate = Math.min(Math.max(rate, 0.5), 1.5);
    }

    if (isWallpaperPaused) {
      video.pause();
    } else {
      const playPromise = video.play();
      if (playPromise && typeof playPromise.catch === "function") {
        playPromise.catch(() => {});
      }
    }
  }, [activeVideoSrc, appearance.wallpaperPlaybackRate, isWallpaperPaused]);

  const builtinDef =
    appearance.wallpaperKind === "builtin"
      ? BUILTIN_WALLPAPERS.find((w) => w.id === appearance.wallpaperId) ?? BUILTIN_WALLPAPERS[0]
      : null;

  const fitClass =
    appearance.wallpaperFit === "contain"
      ? "object-contain"
      : appearance.wallpaperFit === "fill"
        ? "object-fill"
        : "object-cover";

  const mediaFilterStyle = {
    filter:
      appearance.wallpaperBlurPx > 0 ? `blur(${appearance.wallpaperBlurPx}px)` : undefined,
    transform: appearance.wallpaperBlurPx > 0 ? "scale(1.06)" : undefined,
  };

  return (
    <div
      aria-hidden="true"
      data-testid="appearance-wallpaper-layer"
      className="pointer-events-none fixed inset-0 z-0 overflow-hidden bg-background"
    >
      {builtinDef && (
        <div
          data-testid={`wallpaper-builtin-${builtinDef.id}`}
          className={cn(
            "absolute inset-0 scale-105 transform-gpu transition-[filter,opacity,transform] duration-300",
            builtinDef.cssClass,
          )}
          style={{
            filter:
              appearance.wallpaperBlurPx > 0
                ? `blur(${appearance.wallpaperBlurPx}px)`
                : undefined,
          }}
        />
      )}

      {appearance.wallpaperKind === "local" && !isLocalVideo && localBlobUrl && (
        <img
          src={localBlobUrl}
          alt=""
          data-testid="wallpaper-local-image"
          className={cn(
            "h-full w-full transform-gpu transition-[filter,opacity,transform] duration-300",
            fitClass,
          )}
          style={mediaFilterStyle}
        />
      )}

      {activeVideoSrc && (
        <video
          ref={videoRef}
          key={activeVideoSrc}
          src={activeVideoSrc}
          poster={activeVideoPoster}
          data-testid="wallpaper-video-player"
          muted={appearance.wallpaperVideoMuted ?? true}
          loop
          playsInline
          autoPlay={!isWallpaperPaused}
          preload="metadata"
          onError={() => {
            if (workshopWallpaperId) {
              setFailedWorkshopVideoId(workshopWallpaperId);
            }
          }}
          className={cn(
            "h-full w-full transform-gpu transition-[filter,opacity,transform] duration-300",
            fitClass,
          )}
          style={mediaFilterStyle}
        />
      )}

      {appearance.wallpaperKind === "workshop" &&
        workshopWallpaperId &&
        isWorkshopAmbientFallback && (
          <div
            data-testid="wallpaper-workshop-ambient"
            className="absolute inset-0 overflow-hidden"
          >
            <img
              src={getKsMediaUrl("workshop", workshopWallpaperId, "preview")}
              alt=""
              className="ks-ambient-pulse absolute inset-0 h-full w-full scale-110 object-cover blur-2xl saturate-150"
            />
            <img
              src={getKsMediaUrl("workshop", workshopWallpaperId, "preview")}
              alt=""
              data-testid="wallpaper-workshop-preview"
              className={cn(
                "relative h-full w-full transform-gpu transition-[filter,opacity,transform] duration-300",
                fitClass,
              )}
              style={mediaFilterStyle}
            />
          </div>
        )}

      {/* Protective Contrast & Atmospheric Radial/Vignette Scrim */}
      {appearance.wallpaperKind !== "none" && (
        <>
          <div
            className="absolute inset-0 transition-opacity duration-200"
            style={{ backgroundColor: "var(--ks-wallpaper-scrim)" }}
          />
          <div
            data-testid="appearance-atmospheric-scrim"
            className="ks-atmospheric-scrim absolute inset-0 transition-colors duration-200"
            data-source={builtinDef ? "builtin" : "media"}
          />
        </>
      )}
    </div>
  );
}
