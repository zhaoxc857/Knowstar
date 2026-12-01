import { useTranslation } from "react-i18next";
import { Card, CardContent } from "@/components/ui/card";
import { Label, Select } from "@/components/ui/form";
import { useSettings } from "@/app/useSettings";
import { LANG_LABELS, SUPPORTED_LANGS, type Lang } from "@/i18n";
import type { Theme } from "@/lib/ipc";

const THEMES: Theme[] = ["system", "light", "dark"];

export function GeneralSettings() {
  const { t } = useTranslation();
  const { settings, update } = useSettings();
  if (!settings) return null;

  return (
    <Card>
      <CardContent className="grid gap-5 pt-5 sm:grid-cols-[200px_1fr] sm:items-center">
        <Label htmlFor="ui-lang">{t("settings.general.uiLang")}</Label>
        <Select id="ui-lang" value={settings.uiLang} onChange={(e) => update({ uiLang: e.target.value as Lang })}>
          {SUPPORTED_LANGS.map((l) => (
            <option key={l} value={l}>
              {LANG_LABELS[l]}
            </option>
          ))}
        </Select>

        <Label htmlFor="out-lang">{t("settings.general.outputLang")}</Label>
        <Select
          id="out-lang"
          value={settings.outputLang ?? ""}
          onChange={(e) => update({ outputLang: (e.target.value || null) as Lang | null })}
        >
          <option value="">{t("settings.general.outputLangFollowUi")}</option>
          {SUPPORTED_LANGS.map((l) => (
            <option key={l} value={l}>
              {LANG_LABELS[l]}
            </option>
          ))}
        </Select>

        <Label htmlFor="theme">{t("settings.general.theme")}</Label>
        <Select id="theme" value={settings.theme} onChange={(e) => update({ theme: e.target.value as Theme })}>
          {THEMES.map((th) => (
            <option key={th} value={th}>
              {t(`settings.general.themes.${th}`)}
            </option>
          ))}
        </Select>
      </CardContent>
    </Card>
  );
}
