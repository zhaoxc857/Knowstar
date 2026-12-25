import { useEffect, useRef, useSyncExternalStore } from "react";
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
  const pendingMutationsRef = useRef(0);

  const mutation = useMutation({
    mutationFn: (next: AppSettings) => api.settingsSet(next).then(() => next),
    onMutate: async (next) => {
      pendingMutationsRef.current += 1;
      await qc.cancelQueries({ queryKey: SETTINGS_KEY });
      qc.setQueryData(SETTINGS_KEY, next);
    },
    onSettled: () => {
      pendingMutationsRef.current = Math.max(0, pendingMutationsRef.current - 1);
      if (pendingMutationsRef.current === 0) {
        void qc.invalidateQueries({ queryKey: SETTINGS_KEY });
        void qc.invalidateQueries({ queryKey: ["exportTools"] });
      }
    },
  });

  const settings = query.data;
  const resolvedTheme = settings?.theme === "system" || !settings ? (systemDark ? "dark" : "light") : settings.theme;

  useEffect(() => {
    document.documentElement.classList.toggle("dark", resolvedTheme === "dark");
  }, [resolvedTheme]);

  useEffect(() => {
    if (!settings) return;
    document.documentElement.lang = settings.uiLang;
    if (i18n.language !== settings.uiLang) {
      void i18n.changeLanguage(settings.uiLang);
    }
  }, [settings]);

  const update = (patch: Partial<AppSettings> | ((prev: AppSettings) => AppSettings)) => {
    const base = qc.getQueryData<AppSettings>(SETTINGS_KEY) ?? settings;
    if (!base) return;
    const next = typeof patch === "function" ? patch(base) : { ...base, ...patch };
    qc.setQueryData(SETTINGS_KEY, next);
    mutation.mutate(next);
  };

  return { settings, isLoading: query.isLoading, error: query.error, update, resolvedTheme } as const;
}
