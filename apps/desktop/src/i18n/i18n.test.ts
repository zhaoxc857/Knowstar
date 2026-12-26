import { afterEach, describe, expect, it, vi } from "vitest";
import i18n, { detectLang, initI18n } from "@/i18n";
import zhCN from "@/locales/zh-CN.json";
import enUS from "@/locales/en-US.json";

function flatten(obj: unknown, prefix = ""): string[] {
  if (obj === null || typeof obj !== "object") return [prefix];
  return Object.entries(obj as Record<string, unknown>).flatMap(([k, v]) =>
    flatten(v, prefix ? `${prefix}.${k}` : k),
  );
}

function placeholders(obj: Record<string, unknown>, key: string): string[] {
  const value = key.split(".").reduce<unknown>((o, k) => (o as Record<string, unknown>)[k], obj);
  return [...String(value).matchAll(/\{\{(\w+)\}\}/g)].map((m) => m[1]).sort();
}

describe("i18n resources", () => {
  const zhKeys = flatten(zhCN).sort();
  const enKeys = flatten(enUS).sort();

  afterEach(async () => {
    vi.restoreAllMocks();
    await initI18n("zh-CN");
  });

  it("zh-CN and en-US have identical keys", () => {
    expect(enKeys).toEqual(zhKeys);
  });

  it("interpolation placeholders match", () => {
    for (const key of zhKeys) {
      expect(placeholders(enUS, key), key).toEqual(placeholders(zhCN, key));
    }
  });

  it("lazy-loads inactive locale on changeLanguage and switches back cleanly", async () => {
    await i18n.changeLanguage("en-US");
    expect(i18n.language).toBe("en-US");
    expect(i18n.t("home.welcome")).toBe("Welcome to KnowStar");

    await i18n.changeLanguage("zh-CN");
    expect(i18n.language).toBe("zh-CN");
    expect(i18n.t("home.welcome")).toBe("欢迎使用 KnowStar");
  });

  it("keeps the last requested language if a lazy locale is still loading", async () => {
    await initI18n("zh-CN");
    // Ensure an asynchronous load even if an earlier test warmed the locale.
    const load = i18n.loadResources.bind(i18n);
    vi.spyOn(i18n, "loadResources").mockImplementationOnce((...args) => {
      queueMicrotask(() => load(...args));
    });
    await Promise.all([initI18n("en-US"), initI18n("zh-CN")]);
    expect(i18n.language).toBe("zh-CN");
    expect(document.documentElement.lang).toBe("zh-CN");
  });

  it("syncs document.documentElement.lang from index.html zh-CN default during initI18n(detectLang()) and changeLanguage", async () => {
    document.documentElement.lang = "zh-CN";
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("en-US");

    expect(detectLang()).toBe("en-US");
    await initI18n(detectLang());
    expect(i18n.language).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");

    // Re-calling initI18n when i18n.language already matches still heals stale <html lang>
    document.documentElement.lang = "zh-CN";
    await initI18n("en-US");
    expect(document.documentElement.lang).toBe("en-US");

    await i18n.changeLanguage("zh-CN");
    expect(document.documentElement.lang).toBe("zh-CN");

    await i18n.changeLanguage("en-US");
    expect(document.documentElement.lang).toBe("en-US");
  });
});
