import { useEffect, useState } from "react";
import { useQueries } from "@tanstack/react-query";
import { api, type Material, type SectionNode } from "@/lib/ipc";

interface ChapterOptions {
  scopeKind: string;
  scopeId: string;
  materials: Material[];
  active?: boolean;
  initialGoalHint?: string;
  search?: string;
}

/** Course ranks and explicit plan order both come from the backend. Keep that
 * order even when outlines resolve or checkboxes are clicked out of sequence. */
export function useGenerationChapters({
  scopeKind, scopeId, materials, active = true, initialGoalHint, search = "",
}: ChapterOptions) {
  const [selectAllChapters, setSelectAllChapters] = useState(true);
  const [selection, setSelection] = useState<Set<string> | null>(null);
  useEffect(() => {
    setSelectAllChapters(true);
    setSelection(null);
  }, [active, scopeKind, scopeId, initialGoalHint]);

  const queries = useQueries({
    queries: active ? materials.map((material) => ({
      // Whole-course generation resolves the outline locally in the executor.
      enabled: !selectAllChapters,
      queryKey: ["material", material.id],
      queryFn: () => api.materialGet(material.id),
      staleTime: 60_000,
    })) : [],
  });
  const term = search.trim().toLowerCase();
  const materialGroups = materials.map((material, i) => {
    const query = queries[i];
    const source = query?.data?.sections ?? [];
    const allSections = query?.data?.generationOrder?.map((i) => source[i]) ?? source;
    return {
      material,
      loading: query?.isPending ?? false,
      failed: query?.isError && !query.data,
      allSections,
      filteredSections: term ? allSections.filter((s) => s.title.toLowerCase().includes(term)) : allSections,
    };
  });
  const failed = queries.filter((q) => q.isError && !q.data);
  const outlinesPending = failed.length > 0 || materialGroups.some((g) => g.loading);
  const sections = materialGroups.flatMap((g) => g.allSections);
  const allSectionIds = sections.map((s) => s.id);
  const effectiveSelectedSectionIds = selection === null
    ? allSectionIds
    : allSectionIds.filter((id) => selection.has(id));
  const selected = new Set(effectiveSelectedSectionIds);
  const canSubmitChapters = selectAllChapters || (!outlinesPending && selected.size > 0);

  const handleModeChange = (all: boolean) => {
    setSelectAllChapters(all);
    if (!all && !selected.size) setSelection(null);
  };

  const toggleMaterialSections = (items: SectionNode[]) => {
    const check = !items.every((s) => selected.has(s.id));
    const next = new Set(selected);
    for (const { id } of items) {
      if (check) next.add(id);
      else next.delete(id);
    }
    setSelection(next);
  };

  const toggleSection = (id: string) => {
    // A checked parent always includes its subtree in the executor. Clear
    // covering ancestors when excluding a child, leaving siblings intact.
    const parents = new Map(sections.map((s) => [s.id, s.parentId]));
    const children = new Map<string, string[]>();
    for (const s of sections) {
      if (!s.parentId) continue;
      const group = children.get(s.parentId) ?? [];
      group.push(s.id);
      children.set(s.parentId, group);
    }
    const next = new Set(selected);
    const check = !selected.has(id);
    const subtree = new Set([id]);
    for (const current of subtree) {
      for (const child of children.get(current) ?? []) subtree.add(child);
      if (check) next.add(current);
      else next.delete(current);
    }
    if (!check) {
      let ancestor = parents.get(id);
      const visited = new Set<string>();
      while (ancestor && !visited.has(ancestor)) {
        visited.add(ancestor);
        next.delete(ancestor);
        ancestor = parents.get(ancestor);
      }
    }
    setSelection(next);
  };

  return {
    materialGroups, allSectionIds, selectAllChapters, effectiveSelectedSectionIds,
    selected, canSubmitChapters, outlinesPending,
    retryOutlines: failed.length ? () => failed.forEach((q) => void q.refetch()) : null,
    handleModeChange, toggleSection, toggleMaterialSections,
  };
}
