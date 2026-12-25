import i18n, { type BackendModule } from "i18next";
import { initReactI18next } from "react-i18next";

export const SUPPORTED_LANGS = ["zh-CN", "en-US"] as const;
export type Lang = (typeof SUPPORTED_LANGS)[number];

export const LANG_LABELS: Record<Lang, string> = {
  "zh-CN": "简体中文",
  "en-US": "English",
};

const localeLoaders: Record<Lang, () => Promise<{ default: Record<string, unknown> }>> = {
  "zh-CN": () => import("@/locales/zh-CN.json"),
  "en-US": () => import("@/locales/en-US.json"),
};

function normalizeLang(code: string): Lang {
  return code === "en-US" ? "en-US" : "zh-CN";
}

const lazyLocaleBackend: BackendModule = {
  type: "backend",
  init() {},
  read(language, _namespace, callback) {
    const lang = normalizeLang(language);
    localeLoaders[lang]()
      .then((mod) => callback(null, mod.default))
      .catch((err: unknown) => callback(err as Error, null));
  },
};

export function detectLang(): Lang {
  const nav = typeof navigator !== "undefined" ? navigator.language : "zh-CN";
  return nav.toLowerCase().startsWith("zh") ? "zh-CN" : "en-US";
}

let langSyncAttached = false;

function syncDocumentLang(code: string) {
  if (typeof document !== "undefined") {
    document.documentElement.lang = normalizeLang(code);
  }
}

export async function initI18n(lang: Lang) {
  const resolved = normalizeLang(lang);
  if (!langSyncAttached) {
    langSyncAttached = true;
    i18n.on("languageChanged", syncDocumentLang);
  }
  if (i18n.isInitialized) {
    if (i18n.language !== resolved) {
      await i18n.changeLanguage(resolved);
    }
    syncDocumentLang(resolved);
    return i18n;
  }
  await i18n
    .use(lazyLocaleBackend)
    .use(initReactI18next)
    .init({
      lng: resolved,
      supportedLngs: [...SUPPORTED_LANGS],
      load: "currentOnly",
      fallbackLng: (code) =>
        code === "zh-CN" || code === "en-US" ? [] : ["zh-CN"],
      ns: ["translation"],
      defaultNS: "translation",
      interpolation: { escapeValue: false },
      returnNull: false,
    });
  syncDocumentLang(resolved);
  return i18n;
}

export default i18n;
