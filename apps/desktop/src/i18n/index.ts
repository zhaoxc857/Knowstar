import i18n, { type BackendModule } from "i18next";
import { initReactI18next } from "react-i18next";

export const SUPPORTED_LANGS = ["zh-CN", "en-US"] as const;
export type Lang = (typeof SUPPORTED_LANGS)[number];

export const LANG_LABELS: Record<Lang, string> = {
  "zh-CN": "简体中文",
  "en-US": "English",
};

export function languageLabel(code: string): string {
  const lang = SUPPORTED_LANGS.find(value => value === code);
  return lang ? LANG_LABELS[lang] : code;
}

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

let initialization: Promise<unknown> | undefined;
let requestedLang: Lang;

function syncDocumentLang(code: string) {
  const lang = normalizeLang(code);
  if (typeof document !== "undefined" && document.documentElement.lang !== lang) {
    document.documentElement.lang = lang;
  }
}

export async function initI18n(lang: Lang) {
  const resolved = normalizeLang(lang);
  syncDocumentLang(resolved);
  if (!initialization) {
    i18n.on("languageChanged", syncDocumentLang);
    requestedLang = resolved;
    initialization = i18n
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
  }
  if (!i18n.isInitialized) await initialization;
  // Returning to the current language must supersede an in-flight lazy load.
  if (requestedLang !== resolved || i18n.language !== resolved) {
    requestedLang = resolved;
    await i18n.changeLanguage(resolved);
  }
  return i18n;
}

export default i18n;
