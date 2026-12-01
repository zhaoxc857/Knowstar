import { AlertTriangle, FileWarning, Settings } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { buttonVariants } from "@/components/ui/button";

const KNOWN_VISION_SKIP_REASONS = new Set([
  "disabled",
  "no_vision_model",
  "missing_api_key",
  "vision_failed",
  "settings_error",
  "db_lock_error",
]);

export function VisionSkippedBanner({ reason }: { reason: string }) {
  const { t } = useTranslation();
  const reasonText = reason
    ? KNOWN_VISION_SKIP_REASONS.has(reason)
      ? t(`reader.visionSkippedReasons.${reason}`)
      : reason
    : "";
  const showConfigureAction = reason !== "disabled";

  return (
    <div
      role="status"
      data-testid="vision-skipped-banner"
      className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-2.5 text-sm text-amber-900 dark:text-amber-200"
    >
      <div className="flex items-start gap-2.5">
        <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
        <div>
          <div className="font-medium">{t("reader.visionSkippedTitle")}</div>
          {reasonText && <div className="text-xs opacity-90">{reasonText}</div>}
        </div>
      </div>
      {showConfigureAction && (
        <Link
          to="/settings?tab=models"
          className={buttonVariants({ variant: "outline", size: "sm" })}
        >
          <Settings className="size-3.5" />
          {t("reader.visionSkippedAction")}
        </Link>
      )}
    </div>
  );
}

export function LegacyFormatBanner({ detail }: { detail?: string | null }) {
  const { t } = useTranslation();
  return (
    <div
      role="alert"
      data-testid="legacy-format-guidance"
      className="flex items-start gap-3 rounded-lg border border-amber-500/50 bg-amber-500/10 px-4 py-3 text-sm text-amber-950 dark:text-amber-100"
    >
      <FileWarning className="mt-0.5 size-5 shrink-0 text-amber-600 dark:text-amber-400" />
      <div className="space-y-1">
        <div className="font-semibold">{t("import.legacyGuideTitle")}</div>
        <p className="text-xs leading-5 opacity-90">{t("import.legacyGuideBody")}</p>
        {detail && <p className="text-xs font-mono opacity-75">{detail}</p>}
      </div>
    </div>
  );
}
