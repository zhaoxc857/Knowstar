import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "light" | "dark";
export type ThemeSource = "explicit" | "auto";

const THEME_SYNC_EVENT = "ks-theme-sync";

export interface KnowStarThemeMessage {
  source?: unknown;
  type?: unknown;
  theme?: unknown;
}

function detectInitialThemeAndSource(): { theme: ThemeMode; source: ThemeSource } {
  if (typeof document !== "undefined") {
    const attr = document.documentElement.dataset.theme;
    const src = document.documentElement.dataset.ksThemeSource;
    if ((attr === "light" || attr === "dark") && src !== "auto") {
      return { theme: attr, source: "explicit" };
    }
  }
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    if (window.matchMedia("(prefers-color-scheme: dark)").matches) {
      return { theme: "dark", source: "auto" };
    }
  }
  return { theme: "light", source: "auto" };
}

export function resolveInitialTheme(): ThemeMode {
  return detectInitialThemeAndSource().theme;
}

export function applyThemeToDocument(theme: ThemeMode, source: ThemeSource = "explicit"): void {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = theme;
    document.documentElement.dataset.ksThemeSource = source;
  }
}

export function useKnowStarTheme(): [ThemeMode, () => void, (t: ThemeMode) => void] {
  const [theme, setThemeState] = useState<ThemeMode>(() => {
    const { theme: initial, source } = detectInitialThemeAndSource();
    applyThemeToDocument(initial, source);
    return initial;
  });

  const broadcastTheme = useCallback((next: ThemeMode, source: ThemeSource) => {
    applyThemeToDocument(next, source);
    setThemeState(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(
        new CustomEvent<{ theme: ThemeMode; source: ThemeSource }>(THEME_SYNC_EVENT, {
          detail: { theme: next, source },
        }),
      );
    }
  }, []);

  const setTheme = useCallback(
    (next: ThemeMode) => {
      broadcastTheme(next, "explicit");
    },
    [broadcastTheme],
  );

  const toggleTheme = useCallback(() => {
    const currentAttr =
      typeof document !== "undefined" ? document.documentElement.dataset.theme : undefined;
    const base: ThemeMode =
      currentAttr === "dark" || currentAttr === "light" ? currentAttr : theme;
    const next: ThemeMode = base === "dark" ? "light" : "dark";
    broadcastTheme(next, "explicit");
  }, [broadcastTheme, theme]);

  useEffect(() => {
    if (typeof window === "undefined") return;

    const handleSync = (event: Event) => {
      const detail = (event as CustomEvent<{ theme?: ThemeMode }>).detail;
      if (detail && (detail.theme === "light" || detail.theme === "dark")) {
        setThemeState(detail.theme);
      }
    };

    const handleMessage = (event: MessageEvent<unknown>) => {
      if (event.source !== null && event.source !== window.parent && event.source !== window) {
        return;
      }
      const data = event.data as KnowStarThemeMessage | null;
      if (!data || typeof data !== "object") return;
      if (
        data.source === "knowstar-host" &&
        data.type === "set-theme" &&
        (data.theme === "light" || data.theme === "dark")
      ) {
        broadcastTheme(data.theme, "explicit");
      }
    };

    window.addEventListener(THEME_SYNC_EVENT, handleSync);
    window.addEventListener("message", handleMessage);

    let mediaQuery: MediaQueryList | null = null;
    const handleMediaChange = (e: MediaQueryListEvent) => {
      const currentSource = document.documentElement.dataset.ksThemeSource;
      const currentAttr = document.documentElement.dataset.theme;
      const isExplicit =
        currentSource === "explicit" && (currentAttr === "light" || currentAttr === "dark");
      if (!isExplicit) {
        broadcastTheme(e.matches ? "dark" : "light", "auto");
      }
    };

    if (typeof window.matchMedia === "function") {
      mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
      mediaQuery.addEventListener("change", handleMediaChange);
    }

    return () => {
      window.removeEventListener(THEME_SYNC_EVENT, handleSync);
      window.removeEventListener("message", handleMessage);
      mediaQuery?.removeEventListener("change", handleMediaChange);
    };
  }, [broadcastTheme]);

  return [theme, toggleTheme, setTheme];
}
