import { useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { PageHeader } from "@/components/common";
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
    <div className="min-w-0 space-y-4">
      <PageHeader title={t("settings.title")} />
      <div className="ks-segments">
        {TABS.map((key) => (
          <button
            key={key}
            type="button"
            aria-pressed={tab === key}
            onClick={() => setParams({ tab: key })}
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
    </div>
  );
}
