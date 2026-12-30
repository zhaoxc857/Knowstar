import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { api } from "@/lib/ipc";

export function localizedSkillText(field: Record<string, string>, lang: string, fallback: string) {
  return field[lang] || field["en-US"] || field["zh-CN"] || Object.values(field)[0] || fallback;
}

// Current tools, past turns and documents share a catalog, including disabled skills.
export function useSkillCatalog(enabled: boolean) {
  return useQuery({
    queryKey: ["skills"],
    queryFn: async () => {
      const result = await api.skillList();
      return Array.isArray(result) ? result : [];
    },
    enabled,
    retry: false,
    staleTime: 30_000,
  });
}

export function useSkillNames(enabled: boolean) {
  const { i18n } = useTranslation();
  const { data } = useSkillCatalog(enabled);
  return useMemo(() => new Map(data?.map(item => [
    item.id, localizedSkillText(item.name ?? {}, i18n.language, item.id),
  ] as const)), [data, i18n.language]);
}
