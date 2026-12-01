import { useTranslation } from "react-i18next";
import { isAppError } from "@/lib/ipc";

/** Translate an error returned by a Tauri command into a user-facing message. */
export function useErrorText() {
  const { t, i18n } = useTranslation();
  return (e: unknown): string => {
    if (isAppError(e)) {
      const key = `errors.${e.code}`;
      const base = i18n.exists(key) ? t(key) : t("errors.unknown");
      return e.message ? `${base}：${e.message}` : base;
    }
    return e instanceof Error ? e.message : String(e);
  };
}
