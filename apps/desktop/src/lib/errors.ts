import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { isAppError } from "@/lib/ipc";

export const LEGACY_FORMAT_ERROR_CODE = "legacy_format_needs_libreoffice";

export function isLegacyFormatError(e: unknown): boolean {
  return isAppError(e) && e.code === LEGACY_FORMAT_ERROR_CODE;
}

/** Translate an error returned by a Tauri command into a user-facing message. */
export function useErrorText() {
  const { t, i18n } = useTranslation();
  const language = i18n.language ?? "";
  return useCallback(
    (e: unknown): string => {
      if (isAppError(e)) {
        const key = `errors.${e.code}`;
        const base = i18n.exists(key) ? t(key) : t("errors.unknown");
        if (e.code.startsWith("review_") || e.code === "export_tool_busy") return base;
        if (e.code.startsWith("chatgpt_") && i18n.exists(key)) return base;
        const sep = language.startsWith("zh") ? "：" : ": ";
        return e.message ? `${base}${sep}${e.message}` : base;
      }
      return e instanceof Error ? e.message : String(e);
    },
    [t, i18n, language],
  );
}
