import { useEffect, useSyncExternalStore } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import i18n from "@/i18n";
import { api, type AppSettings } from "@/lib/ipc";

const media = typeof window !== "undefined" ? window.matchMedia("(prefers-color-scheme: dark)") : null;

function useSystemDark() {
  return useSyncExternalStore(
    (cb) => {
      media?.addEventListener("change", cb);
      return () => media?.removeEventListener("change", cb);
    },
    () => media?.matches ?? false,
  );
}

export const SETTINGS_KEY = ["settings"] as const;

/** App-wide settings backed by SQLite (via Rust). Applies language and theme side effects. */
export function useSettings() {
  const qc = useQueryClient();
  const query = useQuery({ queryKey: SETTINGS_KEY, queryFn: api.settingsGet });
  const systemDark = useSystemDark();

  const mutation = useMutation({
    mutationFn: (next: AppSettings) => api.settingsSet(next).then(() => next),
    onMutate: (next) => qc.setQueryData(SETTINGS_KEY, next),
    onSettled: () => {
      qc.invalidateQueries({ queryKey: SETTINGS_KEY });
      qc.invalidateQueries({ queryKey: ["exportTools"] });
    },
  });

  const settings = query.data;
  const resolvedTheme = settings?.theme === "system" || !settings ? (systemDark ? "dark" : "light") : settings.theme;

  useEffect(() => {
    document.documentElement.classList.toggle("dark", resolvedTheme === "dark");
  }, [resolvedTheme]);

  useEffect(() => {
    if (settings && i18n.language !== settings.uiLang) {
      void i18n.changeLanguage(settings.uiLang);
      document.documentElement.lang = settings.uiLang;
    }
  }, [settings]);

  const update = (patch: Partial<AppSettings>) => {
    if (settings) mutation.mutate({ ...settings, ...patch });
  };

  return { settings, isLoading: query.isLoading, error: query.error, update, resolvedTheme } as const;
}
