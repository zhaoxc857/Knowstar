import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { api, type ArtifactSummary, type Course, type Material, type StudyPlan } from "@/lib/ipc";
import { quickNotesApi } from "@/lib/quickNotesIpc";

interface DashboardData {
  courses: Course[];
  materials: Material[];
  plans: StudyPlan[];
  artifacts: ArtifactSummary[];
}

export type LearningResultKind = "course" | "material" | "plan" | "note" | "rag" | "artifact" | "mistake";

export interface LearningResult {
  kind: LearningResultKind;
  id: string;
  title: string;
  subtitle?: string | null;
  snippet?: string;
  to: string;
}

export function pastedUrl(text: string) {
  return /^https?:\/\/\S+/i.exec(text.trim())?.[0] ?? null;
}

function excerpt(text: string, needle: string) {
  // Search snippets are inert text. Preserve literal hashes in C# and tags.
  const plain = text.replace(/(^|\s)#{1,6}(?=\s)/g, "$1")
    .replace(/\*\*([^*\n]+)\*\*/g, "$1").replace(/\s+/g, " ").trim();
  const hit = plain.toLowerCase().indexOf(needle);
  const start = Math.max(0, hit - 28);
  const end = start + Math.max(120, needle.length + 56);
  return (start ? "…" : "") + plain.slice(start, end) + (end < plain.length ? "…" : "");
}

const encode = encodeURIComponent;

/** Share the same scope, cache, result ordering and destinations across both search boxes. */
export function useLearningSearch({
  query, enabled, courseId = "", dashboard,
}: {
  query: string; enabled: boolean; courseId?: string; dashboard?: DashboardData;
}) {
  const { t } = useTranslation();
  const text = query.trim();
  const needle = text.toLowerCase();
  const isHome = Boolean(dashboard);
  const active = enabled && !pastedUrl(text);
  const wantsContent = active && text.length >= 2;
  const [settled, setSettled] = useState("");
  useEffect(() => {
    if (!wantsContent) {
      setSettled("");
      return;
    }
    const timer = window.setTimeout(() => setSettled(text), 180);
    return () => window.clearTimeout(timer);
  }, [text, wantsContent]);
  const deep = wantsContent && settled === text;

  // Home can show its existing summaries immediately, but only load the
  // full library on demand. The palette also offers shortcuts when empty.
  const courseQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: active && !isHome, retry: false,
  });
  const materialQuery = useQuery({
    queryKey: ["materials", "all"],
    queryFn: async () => (await api.materialList()) ?? [],
    enabled: (active && !isHome) || deep, staleTime: 30_000, retry: false,
  });
  const planQuery = useQuery({
    queryKey: ["plans"],
    queryFn: async () => (await api.planList()) ?? [],
    enabled: deep && !isHome, staleTime: 30_000, retry: false,
  });
  const artifactQuery = useQuery({
    queryKey: ["artifacts", "all"],
    queryFn: async () => (await api.artifactsList()) ?? [],
    enabled: deep, staleTime: 60_000, retry: false,
  });
  const ragQuery = useQuery({
    queryKey: ["materials", "spotlight-rag", settled, courseId],
    queryFn: async () => (await api.ragSearch({ query: settled, courseId: courseId || null, limit: 8 })) ?? [],
    enabled: deep, staleTime: 30_000, retry: false,
  });
  const notesQuery = useQuery({
    queryKey: ["quick-notes", "spotlight", settled, courseId],
    queryFn: async () => (await quickNotesApi.list({
      query: settled, courseId: courseId || undefined, deleted: false, limit: 6,
    })) ?? [],
    enabled: deep, staleTime: 0, retry: false,
  });
  const mistakesQuery = useQuery({
    queryKey: ["mistakes", "spotlight", courseId],
    queryFn: async () => (await api.mistakesList({ courseId: courseId || null })) ?? [],
    enabled: deep, staleTime: 60_000, retry: false,
  });

  const courses = dashboard?.courses ?? courseQuery.data;
  const plans = dashboard?.plans ?? (deep ? planQuery.data : undefined);
  const materials = materialQuery.isError ? undefined : materialQuery.data ?? dashboard?.materials;
  const artifacts = artifactQuery.isError ? undefined : (deep ? artifactQuery.data : undefined) ?? dashboard?.artifacts;
  const canResolveStandalone = (isHome || courseQuery.isSuccess) && materialQuery.isSuccess && !materialQuery.isFetching;
  const notes = deep && !notesQuery.isFetching && !notesQuery.isError ? notesQuery.data : undefined;
  const passages = deep && !ragQuery.isFetching && !ragQuery.isError ? ragQuery.data : undefined;
  const mistakes = deep && !mistakesQuery.isFetching && !mistakesQuery.isError ? mistakesQuery.data : undefined;
  const results = useMemo(() => {
    const items: LearningResult[] = [];
    if (!active || (isHome && !text)) return items;
    const scoped = (id?: string | null) => !courseId || id === courseId;
    const matches = (s?: string | null) => s?.toLowerCase().includes(needle);
    const explicit = new Map(courses?.filter(c => !c.isImplicit).map(c => [c.id, c.title]));
    let count = 0;
    for (const c of courses ?? []) {
      if (c.isImplicit || !scoped(c.id) || !(matches(c.title) || matches(c.description))) continue;
      items.push({ kind: "course", id: c.id, title: c.title,
        subtitle: c.description || t("courses.materialCount", { count: c.materialCount }),
        to: "/courses/" + encode(c.id) });
      if (++count >= (text ? 8 : 4)) break;
    }
    count = 0;
    for (const m of materials ?? []) {
      if (!scoped(m.courseId) || !(matches(m.title) || matches(m.kind) || matches(m.filePath))) continue;
      items.push({ kind: "material", id: m.id, title: m.title,
        subtitle: explicit.get(m.courseId) ?? [m.kind?.toUpperCase(), t("common.pages", { count: m.pageCount })].filter(Boolean).join(" · "),
        to: "/reader/" + encode(m.id) });
      if (++count >= (text ? 10 : 5)) break;
    }
    count = 0;
    for (const p of plans ?? []) {
      if (!scoped(p.courseId) || !(matches(p.title) || matches(p.goal))) continue;
      items.push({ kind: "plan", id: p.id, title: p.title, subtitle: p.goal, to: "/plans/" + encode(p.id) });
      if (++count >= 6) break;
    }
    for (const note of notes ?? []) {
      if (note.deletedAt != null || !scoped(note.courseId)) continue;
      items.push({ kind: "note", id: note.id, title: note.title || note.materialTitleSnapshot,
        subtitle: note.title ? note.materialTitleSnapshot : note.courseTitle,
        snippet: excerpt(note.excerpt ?? "", needle),
        to: "/notes?material=" + encode(note.materialId) });
    }
    const passageItems: LearningResult[] = [];
    for (const hit of passages ?? []) {
      if (!scoped(hit.courseId)) continue;
      const start = Math.max(1, hit.pageStart || 1);
      const end = Math.max(start, hit.pageEnd || start);
      const section = hit.sectionTitle && hit.sectionTitle !== hit.materialTitle
        ? excerpt(hit.sectionTitle, needle) : "";
      passageItems.push({ kind: "rag", id: hit.chunkId,
        title: [hit.materialTitle, section].filter(Boolean).join(" · "),
        subtitle: end > start ? t("spotlight.rag.pageRangeBadge", { start, end }) : t("spotlight.rag.pageBadge", { page: start }),
        snippet: excerpt(hit.snippet ?? "", needle),
        to: "/reader/" + encode(hit.materialId) + "?page=" + start + "&chunkId=" + encode(hit.chunkId) });
    }
    // Keep text hits ahead of semantic neighbours without splitting a palette group.
    const direct = (item: LearningResult) => matches(item.title) || matches(item.snippet);
    const hasDirectPassage = passageItems.some(direct);
    if (hasDirectPassage) {
      items.push(...passageItems.filter(direct), ...passageItems.filter(item => !direct(item)));
    }
    count = 0;
    for (const a of artifacts ?? []) {
      if (!scoped(a.courseId) || ![a.title, a.stage, a.skillId, a.outputType].some(matches)) continue;
      items.push({ kind: "artifact", id: a.id, title: a.title,
        subtitle: explicit.get(a.courseId ?? "") ?? [a.stage, a.outputType].filter(Boolean).join(" · "),
        to: "/artifacts/" + encode(a.id) });
      if (++count >= 6) break;
    }
    count = 0;
    for (const m of mistakes ?? []) {
      // Mistakes reference a course, including the private container of a
      // standalone file. Wait for membership before constructing that link.
      if (!scoped(m.courseId) || (!explicit.has(m.courseId) && !canResolveStandalone)) continue;
      const body = [m.notes, m.diagnosis, m.errorReason, m.flawedRule, m.invariantRule, m.explanation].find(matches);
      if (!body && ![m.stem, m.kpTitle, m.errorType].some(matches)) continue;
      const files = explicit.has(m.courseId) ? [] : materials?.filter(file => file.courseId === m.courseId);
      const base = files?.length === 1 ? "/files?tab=mistakes&materialId=" + encode(files[0].id)
        : "/courses/" + encode(m.courseId) + "?tab=mistakes";
      items.push({ kind: "mistake", id: m.id, title: excerpt(m.stem || m.kpTitle || m.id, needle),
        subtitle: [m.kpTitle, t("mistakes.errorTypes." + m.errorType, { defaultValue: m.errorType })].filter(Boolean).join(" · "),
        snippet: body ? excerpt(body, needle) : undefined,
        to: base + "&mistakeId=" + encode(m.id) });
      if (++count >= 6) break;
    }
    if (!hasDirectPassage) items.push(...passageItems);
    return items;
  }, [active, isHome, text, needle, courseId, courses, materials, plans, artifacts, notes, passages, mistakes, canResolveStandalone, t]);

  const sources = [
    ...(active && !isHome ? [courseQuery, materialQuery] : []),
    ...(deep ? [isHome ? materialQuery : planQuery, artifactQuery, notesQuery, ragQuery, mistakesQuery] : []),
  ];
  return {
    results, deep,
    searching: (wantsContent && !deep) || sources.some(s => s.isFetching),
    failedSources: sources.filter(s => s.isError && !s.isFetching),
  };
}
