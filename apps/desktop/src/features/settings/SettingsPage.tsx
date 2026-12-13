import { useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { PageHeader } from "@/components/common";
import { cn } from "@/lib/utils";
import { GeneralSettings } from "./GeneralSettings";
import { AppearanceSettings } from "./AppearanceSettings";
import { ModelSettings } from "./ModelSettings";
import { BackupSyncSettings } from "./BackupSyncSettings";
import { AboutSettings } from "./AboutSettings";

const TABS = ["general", "appearance", "models", "backupSync", "about"] as const;
type Tab = (typeof TABS)[number];

export function SettingsPage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const tab = (TABS as readonly string[]).includes(params.get("tab") ?? "")
    ? (params.get("tab") as Tab)
    : "general";

  return (
    <>
      <PageHeader title={t("settings.title")} />
      <div className="ks-glass-surface mb-6 inline-flex max-w-full gap-1 overflow-x-auto rounded-2xl border p-1">
        {TABS.map((key) => (
          <button
            key={key}
            type="button"
            onClick={() => setParams({ tab: key })}
            className={cn(
              "shrink-0 whitespace-nowrap rounded-xl px-4 py-1.5 text-sm transition-all",
              tab === key
                ? "ks-glass-pill border font-medium text-foreground"
                : "border border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            {t(`settings.tabs.${key}`)}
          </button>
        ))}
      </div>
      {tab === "general" && <GeneralSettings />}
      {tab === "appearance" && <AppearanceSettings />}
      {tab === "models" && <ModelSettings />}
      {tab === "backupSync" && <BackupSyncSettings />}
      {tab === "about" && <AboutSettings />}
    </>
  );
}
