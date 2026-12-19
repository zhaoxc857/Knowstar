import { describe, expect, it } from "vitest";
import i18n from "@/i18n";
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
});
