import { useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { PageHeader } from "@/components/common";
import { cn } from "@/lib/utils";
import { GeneralSettings } from "./GeneralSettings";
import { ModelSettings } from "./ModelSettings";
import { AboutSettings } from "./AboutSettings";

const TABS = ["general", "models", "about"] as const;
type Tab = (typeof TABS)[number];

export function SettingsPage() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const tab = (TABS as readonly string[]).includes(params.get("tab") ?? "") ? (params.get("tab") as Tab) : "general";

  return (
    <>
      <PageHeader title={t("settings.title")} />
      <div className="mb-6 flex gap-1 overflow-x-auto border-b border-border">
        {TABS.map((key) => (
          <button
            key={key}
            onClick={() => setParams({ tab: key })}
            className={cn(
              "-mb-px shrink-0 whitespace-nowrap border-b-2 px-4 py-2 text-sm transition-colors",
              tab === key ? "border-primary font-medium text-foreground" : "border-transparent text-muted-foreground hover:text-foreground",
            )}
          >
            {t(`settings.tabs.${key}`)}
          </button>
        ))}
      </div>
      {tab === "general" && <GeneralSettings />}
      {tab === "models" && <ModelSettings />}
      {tab === "about" && <AboutSettings />}
    </>
  );
}
