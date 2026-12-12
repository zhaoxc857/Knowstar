import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import zhCN from "@/locales/zh-CN.json";
import enUS from "@/locales/en-US.json";

export const SUPPORTED_LANGS = ["zh-CN", "en-US"] as const;
export type Lang = (typeof SUPPORTED_LANGS)[number];

export const LANG_LABELS: Record<Lang, string> = {
  "zh-CN": "简体中文",
  "en-US": "English",
};

export const resources = {
  "zh-CN": { translation: zhCN },
  "en-US": { translation: enUS },
} as const;

export function detectLang(): Lang {
  const nav = typeof navigator !== "undefined" ? navigator.language : "zh-CN";
  return nav.toLowerCase().startsWith("zh") ? "zh-CN" : "en-US";
}

export async function initI18n(lang: Lang) {
  if (i18n.isInitialized) {
    if (i18n.language !== lang) {
      await i18n.changeLanguage(lang);
    }
    return i18n;
  }
  await i18n.use(initReactI18next).init({
    resources,
    lng: lang,
    fallbackLng: "zh-CN",
    interpolation: { escapeValue: false },
    returnNull: false,
  });
  return i18n;
}

export default i18n;
