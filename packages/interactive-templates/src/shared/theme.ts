import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "light" | "dark";

export interface KnowStarThemeMessage {
  source?: unknown;
  type?: unknown;
  theme?: unknown;
}

export function resolveInitialTheme(): ThemeMode {
  if (typeof document !== "undefined") {
    const attr = document.documentElement.dataset.theme;
    if (attr === "light" || attr === "dark") {
      return attr;
    }
  }
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    if (window.matchMedia("(prefers-color-scheme: dark)").matches) {
      return "dark";
    }
  }
  return "light";
}

export function applyThemeToDocument(theme: ThemeMode): void {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = theme;
  }
}

export function useKnowStarTheme(): [ThemeMode, () => void, (t: ThemeMode) => void] {
  const [theme, setThemeState] = useState<ThemeMode>(() => {
    const initial = resolveInitialTheme();
    applyThemeToDocument(initial);
    return initial;
  });

  const setTheme = useCallback((next: ThemeMode) => {
    applyThemeToDocument(next);
    setThemeState(next);
  }, []);

  const toggleTheme = useCallback(() => {
    setThemeState((prev) => {
      const next: ThemeMode = prev === "dark" ? "light" : "dark";
      applyThemeToDocument(next);
      return next;
    });
  }, []);

  useEffect(() => {
    applyThemeToDocument(theme);
  }, [theme]);

  useEffect(() => {
    if (typeof window === "undefined") return;

    const handleMessage = (event: MessageEvent<unknown>) => {
      const data = event.data as KnowStarThemeMessage | null;
      if (!data || typeof data !== "object") return;
      if (
        data.source === "knowstar-host" &&
        data.type === "set-theme" &&
        (data.theme === "light" || data.theme === "dark")
      ) {
        setTheme(data.theme);
      }
    };

    window.addEventListener("message", handleMessage);

    let mediaQuery: MediaQueryList | null = null;
    const handleMediaChange = (e: MediaQueryListEvent) => {
      const explicit = document.documentElement.dataset.theme;
      if (explicit !== "light" && explicit !== "dark") {
        setTheme(e.matches ? "dark" : "light");
      }
    };

    if (typeof window.matchMedia === "function") {
      mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
      mediaQuery.addEventListener("change", handleMediaChange);
    }

    return () => {
      window.removeEventListener("message", handleMessage);
      mediaQuery?.removeEventListener("change", handleMediaChange);
    };
  }, [setTheme]);

  return [theme, toggleTheme, setTheme];
}
