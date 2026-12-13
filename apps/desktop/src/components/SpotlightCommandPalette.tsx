import {
  type ComponentType,
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  BookOpen,
  BookOpenCheck,
  CalendarCheck,
  CornerDownLeft,
  Eye,
  FileText,
  FlaskConical,
  FolderKanban,
  Globe,
  GraduationCap,
  Home,
  LayoutGrid,
  ListChecks,
  Loader2,
  PanelTop,
  Puzzle,
  Scissors,
  Search,
  Settings,
  Sparkles,
  SunMoon,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { reconcileIncompatiblePresetPatch, useAppearance } from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { QuickClipModal } from "@/components/QuickClipModal";
import {
  api,
  type ArtifactSummary,
  type Course,
  type Material,
  type MistakeView,
  type PaperView,
  type ResearchProjectView,
  type SearchHit,
  type SkillView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  toggleChromeLayout,
  toggleWidgetStyle,
  toggleZenPeek,
  useUiStyleStore,
} from "@/stores/uiStyleStore";

export const QUICK_CLIP_PREFILL_EVENT = "knowstar:quick-clip-prefill";

const HTTP_URL_PATTERN = /^https?:\/\/\S+/i;
const DEEP_SEARCH_DEBOUNCE_MS = 180;

type SpotlightGroupKey =
  | "actions"
  | "navigation"
  | "courses"
  | "materials"
  | "rag"
  | "papers"
  | "researchProjects"
  | "artifacts"
  | "mistakes"
  | "skills";

interface SpotlightItem {
  id: string;
  testId: string;
  group: SpotlightGroupKey;
  label: string;
  snippet?: string;
  subtitle?: string;
  keywords: string;
  icon: ComponentType<{ className?: string }>;
  onSelect: () => void;
}

const GROUP_ORDER: readonly SpotlightGroupKey[] = [
  "actions",
  "navigation",
  "courses",
  "materials",
  "rag",
  "papers",
  "researchProjects",
  "artifacts",
  "mistakes",
  "skills",
] as const;

const ROUTE_ENTRIES = [
  { key: "home", to: "/", icon: Home, keywords: "home dashboard index" },
  { key: "courses", to: "/courses", icon: BookOpen, keywords: "courses class syllabus" },
  { key: "files", to: "/files", icon: FileText, keywords: "standalone files single pdf pptx" },
  {
    key: "reviewStudio",
    to: "/review-studio",
    icon: BookOpenCheck,
    keywords: "review studio exam guide summary",
  },
  { key: "plans", to: "/plans", icon: CalendarCheck, keywords: "study plans schedule deadline" },
  {
    key: "research",
    to: "/research",
    icon: GraduationCap,
    keywords: "research papers arxiv zotero literature",
  },
  { key: "skills", to: "/skills", icon: Puzzle, keywords: "skills workflow custom prompt" },
  {
    key: "playground",
    to: "/playground",
    icon: FlaskConical,
    keywords: "model playground chat llm rag",
  },
  {
    key: "settings",
    to: "/settings",
    icon: Settings,
    keywords: "settings appearance wallpaper models theme",
  },
] as const;

function localizedSkillText(map: Record<string, string>, lang: string, fallback: string): string {
  return map[lang] ?? map["zh-CN"] ?? map["en-US"] ?? Object.values(map)[0] ?? fallback;
}

export interface SpotlightCommandPaletteProps {
  isOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}

export function SpotlightCommandPalette({
  isOpen: controlledOpen,
  onOpenChange,
}: SpotlightCommandPaletteProps = {}) {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { settings, update: updateSettings, resolvedTheme } = useSettings();
  const { appearance, updateAppearance } = useAppearance();
  const uiStyle = useUiStyleStore();
  const openTaskDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const open = controlledOpen !== undefined ? controlledOpen : uncontrolledOpen;

  const setOpen = useCallback(
    (next: boolean) => {
      if (controlledOpen === undefined) {
        setUncontrolledOpen(next);
      }
      onOpenChange?.(next);
    },
    [controlledOpen, onOpenChange],
  );

  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [clipOpen, setClipOpen] = useState(false);
  const [pendingPrefillUrl, setPendingPrefillUrl] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const openRef = useRef(open);
  const setOpenRef = useRef(setOpen);

  useEffect(() => {
    openRef.current = open;
    setOpenRef.current = setOpen;
  }, [open, setOpen]);

  // Register global Ctrl+K / Cmd+K shortcut once on mount (never re-attach on renders/typing).
  useEffect(() => {
    const handleGlobalKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        const next = !openRef.current;
        openRef.current = next;
        setOpenRef.current(next);
      }
    };
    window.addEventListener("keydown", handleGlobalKeyDown);
    return () => window.removeEventListener("keydown", handleGlobalKeyDown);
  }, []);

  useEffect(() => {
    if (!open) {
      setQuery("");
      setDebouncedQuery("");
      setActiveIndex(0);
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      inputRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [open]);

  useEffect(() => {
    if (clipOpen && pendingPrefillUrl) {
      window.dispatchEvent(
        new CustomEvent(QUICK_CLIP_PREFILL_EVENT, {
          detail: { url: pendingPrefillUrl },
        }),
      );
      setPendingPrefillUrl(null);
    }
  }, [clipOpen, pendingPrefillUrl]);

  const trimmedQuery = query.trim();
  const normalizedQuery = trimmedQuery.toLowerCase();
  const isTypedHttpUrl = HTTP_URL_PATTERN.test(trimmedQuery);

  useEffect(() => {
    if (!open || trimmedQuery.length < 2 || isTypedHttpUrl) {
      setDebouncedQuery("");
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedQuery(trimmedQuery);
    }, DEEP_SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [isTypedHttpUrl, open, trimmedQuery]);

  const deepSearchEnabled =
    open && debouncedQuery.length >= 2 && !HTTP_URL_PATTERN.test(debouncedQuery);
  const normalizedDebounced = debouncedQuery.toLowerCase();

  const coursesQuery = useQuery({
    queryKey: ["courses"],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: open,
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", "spotlight"],
    queryFn: async () => (await api.materialList()) ?? [],
    enabled: open,
  });

  const ragQuery = useQuery({
    queryKey: ["spotlight", "rag", debouncedQuery],
    queryFn: async () => {
      try {
        return (await api.ragSearch({ query: debouncedQuery, limit: 8 })) ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 30_000,
    retry: false,
  });

  const papersQuery = useQuery({
    queryKey: ["spotlight", "papers", debouncedQuery],
    queryFn: async () => {
      try {
        const res = await api.researchPaperList({ search: debouncedQuery, limit: 8 });
        return res?.items ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 30_000,
    retry: false,
  });

  const researchProjectsQuery = useQuery({
    queryKey: ["spotlight", "researchProjects"],
    queryFn: async () => {
      try {
        return (await api.researchProjectList()) ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 60_000,
    retry: false,
  });

  const artifactsQuery = useQuery({
    queryKey: ["spotlight", "artifacts"],
    queryFn: async () => {
      try {
        return (await api.artifactsList()) ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 60_000,
    retry: false,
  });

  const mistakesQuery = useQuery({
    queryKey: ["spotlight", "mistakes"],
    queryFn: async () => {
      try {
        return (await api.mistakesList()) ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 60_000,
    retry: false,
  });

  const skillsQuery = useQuery({
    queryKey: ["spotlight", "skills"],
    queryFn: async () => {
      try {
        return (await api.skillList()) ?? [];
      } catch {
        return [];
      }
    },
    enabled: deepSearchEnabled,
    staleTime: 60_000,
    retry: false,
  });

  const allCourses = useMemo<Course[]>(() => {
    const fetched = coursesQuery.data ?? [];
    return fetched.filter((c) => !c.isImplicit);
  }, [coursesQuery.data]);

  const allMaterials = useMemo<Material[]>(() => {
    if (!open) return [];
    const byId = new Map<string, Material>();
    for (const m of materialsQuery.data ?? []) {
      byId.set(m.id, m);
    }
    const cachedEntries = qc.getQueriesData<Material[]>({ queryKey: ["materials"] });
    for (const [, list] of cachedEntries) {
      if (Array.isArray(list)) {
        for (const m of list) {
          if (m && typeof m.id === "string" && !byId.has(m.id)) {
            byId.set(m.id, m);
          }
        }
      }
    }
    return [...byId.values()];
  }, [materialsQuery.data, open, qc]);

  const ragHits = useMemo<SearchHit[]>(
    () => (deepSearchEnabled ? (ragQuery.data ?? []) : []),
    [deepSearchEnabled, ragQuery.data],
  );

  const matchedPapers = useMemo<PaperView[]>(
    () => (deepSearchEnabled ? (papersQuery.data ?? []).slice(0, 8) : []),
    [deepSearchEnabled, papersQuery.data],
  );

  const matchedResearchProjects = useMemo<ResearchProjectView[]>(() => {
    if (!deepSearchEnabled) return [];
    return (researchProjectsQuery.data ?? [])
      .filter((project) => {
        const hay = `${project.title} ${project.description ?? ""} ${project.field ?? ""} ${(project.tags ?? []).join(" ")}`.toLowerCase();
        return hay.includes(normalizedDebounced);
      })
      .slice(0, 6);
  }, [deepSearchEnabled, normalizedDebounced, researchProjectsQuery.data]);

  const matchedArtifacts = useMemo<ArtifactSummary[]>(() => {
    if (!deepSearchEnabled) return [];
    return (artifactsQuery.data ?? [])
      .filter((art) => {
        const hay = `${art.title} ${art.stage} ${art.skillId} ${art.outputType}`.toLowerCase();
        return hay.includes(normalizedDebounced);
      })
      .slice(0, 6);
  }, [artifactsQuery.data, deepSearchEnabled, normalizedDebounced]);

  const matchedMistakes = useMemo<MistakeView[]>(() => {
    if (!deepSearchEnabled) return [];
    return (mistakesQuery.data ?? [])
      .filter((mistake) => {
        const hay = `${mistake.stem} ${mistake.kpTitle ?? ""} ${mistake.notes ?? ""} ${mistake.diagnosis ?? ""} ${mistake.errorReason ?? ""} ${mistake.errorType}`.toLowerCase();
        return hay.includes(normalizedDebounced);
      })
      .slice(0, 6);
  }, [deepSearchEnabled, mistakesQuery.data, normalizedDebounced]);

  const matchedSkills = useMemo<SkillView[]>(() => {
    if (!deepSearchEnabled) return [];
    return (skillsQuery.data ?? [])
      .filter((skill) => {
        const names = Object.values(skill.name ?? {}).join(" ");
        const descs = Object.values(skill.description ?? {}).join(" ");
        const hay = `${skill.id} ${skill.stage} ${names} ${descs}`.toLowerCase();
        return hay.includes(normalizedDebounced);
      })
      .slice(0, 6);
  }, [deepSearchEnabled, normalizedDebounced, skillsQuery.data]);

  const isDeepSearching =
    deepSearchEnabled && (ragQuery.isFetching || papersQuery.isFetching);

  const launchQuickClip = useCallback(
    (prefillUrl?: string) => {
      setOpen(false);
      if (prefillUrl) {
        setPendingPrefillUrl(prefillUrl);
      }
      setClipOpen(true);
    },
    [setOpen],
  );

  const handleTogglePolarity = useCallback(() => {
    const nextTheme = resolvedTheme === "dark" ? "light" : "dark";
    if (settings) {
      updateSettings({ theme: nextTheme });
    }
    const patch = reconcileIncompatiblePresetPatch(appearance, nextTheme);
    if (patch) {
      updateAppearance(patch);
    }
    setOpen(false);
  }, [
    appearance,
    resolvedTheme,
    setOpen,
    settings,
    updateAppearance,
    updateSettings,
  ]);

  const items = useMemo<SpotlightItem[]>(() => {
    const result: SpotlightItem[] = [];

    const actionItems: SpotlightItem[] = [];
    if (isTypedHttpUrl) {
      actionItems.push({
        id: "action-clip-typed-url",
        testId: "spotlight-action-clipTypedUrl",
        group: "actions",
        label: t("spotlight.actions.clipTypedUrl", { url: trimmedQuery }),
        keywords: trimmedQuery,
        icon: Globe,
        onSelect: () => launchQuickClip(trimmedQuery),
      });
    }

    actionItems.push(
      {
        id: "action-quick-clip",
        testId: "spotlight-action-quickClip",
        group: "actions",
        label: t("spotlight.actions.quickClip"),
        keywords: "quick clip markdown url web paste 剪藏 网页 链接",
        icon: Scissors,
        onSelect: () => launchQuickClip(isTypedHttpUrl ? trimmedQuery : undefined),
      },
      {
        id: "action-toggle-polarity",
        testId: "spotlight-action-togglePolarity",
        group: "actions",
        label: t("spotlight.actions.togglePolarity"),
        keywords: "theme light dark polarity 明暗 主题 深色 浅色",
        icon: SunMoon,
        onSelect: handleTogglePolarity,
      },
      {
        id: "action-toggle-widget-style",
        testId: "spotlight-action-toggleWidgetStyle",
        group: "actions",
        label: t("spotlight.actions.toggleWidgetStyle"),
        subtitle:
          uiStyle.widgetStyle === "bento"
            ? t("quickAppearance.widgetBento")
            : t("quickAppearance.widgetClassic"),
        keywords: "bento classic widget dashboard 小组件 经典 看板",
        icon: LayoutGrid,
        onSelect: () => {
          toggleWidgetStyle();
          setOpen(false);
        },
      },
      {
        id: "action-toggle-chrome-layout",
        testId: "spotlight-action-toggleChromeLayout",
        group: "actions",
        label: t("spotlight.actions.toggleChromeLayout"),
        subtitle:
          uiStyle.chromeLayout === "floating"
            ? t("quickAppearance.chromeFloating")
            : t("quickAppearance.chromeDocked"),
        keywords: "floating island docked sidebar topbar chrome 悬浮 灵动岛 停靠 导航栏",
        icon: PanelTop,
        onSelect: () => {
          toggleChromeLayout();
          setOpen(false);
        },
      },
      {
        id: "action-toggle-zen-peek",
        testId: "spotlight-action-toggleZenPeek",
        group: "actions",
        label: t("spotlight.actions.toggleZenPeek"),
        keywords: "zen peek wallpaper admire 禅意 赏景 壁纸",
        icon: Eye,
        onSelect: () => {
          toggleZenPeek();
          setOpen(false);
        },
      },
      {
        id: "action-open-task-drawer",
        testId: "spotlight-action-openTaskDrawer",
        group: "actions",
        label: t("spotlight.actions.openTaskDrawer"),
        keywords: "tasks queue drawer background 任务 队列 后台",
        icon: ListChecks,
        onSelect: () => {
          setOpen(false);
          openTaskDrawer();
        },
      },
    );

    const navItems: SpotlightItem[] = ROUTE_ENTRIES.map((entry) => {
      const label = t(`nav.${entry.key}`);
      return {
        id: `nav-${entry.key}`,
        testId: `spotlight-nav-${entry.key}`,
        group: "navigation",
        label,
        subtitle: entry.to,
        keywords: `${label} ${entry.keywords} ${entry.to}`,
        icon: entry.icon,
        onSelect: () => {
          setOpen(false);
          navigate(entry.to);
        },
      };
    });

    const matchesQuery = (candidate: string) => {
      if (!normalizedQuery) return true;
      return candidate.toLowerCase().includes(normalizedQuery);
    };

    for (const item of actionItems) {
      if (
        item.id === "action-clip-typed-url" ||
        matchesQuery(`${item.label} ${item.subtitle ?? ""} ${item.keywords}`)
      ) {
        result.push(item);
      }
    }

    for (const item of navItems) {
      if (matchesQuery(`${item.label} ${item.keywords}`)) {
        result.push(item);
      }
    }

    const matchedCourses = allCourses
      .filter((c) => matchesQuery(`${c.title} ${c.description ?? ""}`))
      .slice(0, normalizedQuery ? 8 : 4);

    for (const course of matchedCourses) {
      result.push({
        id: `course-${course.id}`,
        testId: `spotlight-course-${course.id}`,
        group: "courses",
        label: course.title,
        subtitle: t("courses.materialCount", { count: course.materialCount }),
        keywords: course.title,
        icon: BookOpen,
        onSelect: () => {
          setOpen(false);
          navigate(`/courses/${course.id}`);
        },
      });
    }

    const matchedMaterials = allMaterials
      .filter((m) => matchesQuery(`${m.title} ${m.kind} ${m.filePath}`))
      .slice(0, normalizedQuery ? 10 : 5);

    for (const mat of matchedMaterials) {
      result.push({
        id: `material-${mat.id}`,
        testId: `spotlight-material-${mat.id}`,
        group: "materials",
        label: mat.title,
        subtitle: `${mat.kind.toUpperCase()} · ${t("common.pages", { count: mat.pageCount })}`,
        keywords: `${mat.title} ${mat.kind}`,
        icon: FileText,
        onSelect: () => {
          setOpen(false);
          navigate(`/reader/${mat.id}`);
        },
      });
    }

    for (const hit of ragHits) {
      const pageStart = Math.max(1, hit.pageStart || 1);
      const pageEnd = Math.max(pageStart, hit.pageEnd || pageStart);
      const pageLabel =
        pageEnd > pageStart
          ? t("spotlight.rag.pageRangeBadge", { start: pageStart, end: pageEnd })
          : t("spotlight.rag.pageBadge", { page: pageStart });
      const titleLabel =
        hit.sectionTitle && hit.sectionTitle !== hit.materialTitle
          ? `${hit.materialTitle} · ${hit.sectionTitle}`
          : hit.materialTitle;
      result.push({
        id: `rag-${hit.chunkId}`,
        testId: `spotlight-rag-${hit.chunkId}`,
        group: "rag",
        label: titleLabel,
        snippet: hit.snippet,
        subtitle: pageLabel,
        keywords: `${hit.materialTitle} ${hit.sectionTitle} ${hit.snippet}`,
        icon: Sparkles,
        onSelect: () => {
          setOpen(false);
          navigate(
            `/reader/${hit.materialId}?page=${pageStart}&chunkId=${encodeURIComponent(hit.chunkId)}`,
          );
        },
      });
    }

    for (const paper of matchedPapers) {
      const metaParts = [
        paper.year ? String(paper.year) : null,
        paper.venue || null,
        paper.authors.length > 0 ? paper.authors.slice(0, 2).join(", ") : null,
      ].filter(Boolean);
      result.push({
        id: `paper-${paper.id}`,
        testId: `spotlight-paper-${paper.id}`,
        group: "papers",
        label: paper.title,
        subtitle: metaParts.join(" · ") || undefined,
        keywords: `${paper.title} ${paper.venue ?? ""}`,
        icon: GraduationCap,
        onSelect: () => {
          setOpen(false);
          if (paper.materialId) {
            navigate(`/reader/${paper.materialId}`);
          } else {
            navigate(`/research?tab=library&paperId=${encodeURIComponent(paper.id)}`);
          }
        },
      });
    }

    for (const project of matchedResearchProjects) {
      result.push({
        id: `research-project-${project.id}`,
        testId: `spotlight-research-project-${project.id}`,
        group: "researchProjects",
        label: project.title,
        subtitle: project.field || project.description || undefined,
        keywords: project.title,
        icon: FolderKanban,
        onSelect: () => {
          setOpen(false);
          navigate(`/research/${project.id}`);
        },
      });
    }

    for (const art of matchedArtifacts) {
      result.push({
        id: `artifact-${art.id}`,
        testId: `spotlight-artifact-${art.id}`,
        group: "artifacts",
        label: art.title,
        subtitle: `${art.stage} · ${art.outputType}`,
        keywords: art.title,
        icon: BookOpenCheck,
        onSelect: () => {
          setOpen(false);
          navigate(`/artifacts/${art.id}`);
        },
      });
    }

    for (const mistake of matchedMistakes) {
      const label = mistake.stem.trim() || mistake.kpTitle || mistake.id;
      const subtitle = [mistake.kpTitle, mistake.errorType].filter(Boolean).join(" · ");
      result.push({
        id: `mistake-${mistake.id}`,
        testId: `spotlight-mistake-${mistake.id}`,
        group: "mistakes",
        label,
        subtitle: subtitle || undefined,
        keywords: label,
        icon: AlertTriangle,
        onSelect: () => {
          setOpen(false);
          navigate(`/courses/${mistake.courseId}?tab=mistakes`);
        },
      });
    }

    for (const skill of matchedSkills) {
      const label = localizedSkillText(skill.name ?? {}, i18n.language, skill.id);
      const desc = localizedSkillText(skill.description ?? {}, i18n.language, "");
      result.push({
        id: `skill-${skill.id}`,
        testId: `spotlight-skill-${skill.id}`,
        group: "skills",
        label,
        subtitle: desc || skill.id,
        keywords: `${label} ${skill.id}`,
        icon: Puzzle,
        onSelect: () => {
          setOpen(false);
          navigate("/skills");
        },
      });
    }

    return result;
  }, [
    allCourses,
    allMaterials,
    handleTogglePolarity,
    i18n.language,
    isTypedHttpUrl,
    launchQuickClip,
    matchedArtifacts,
    matchedMistakes,
    matchedPapers,
    matchedResearchProjects,
    matchedSkills,
    navigate,
    normalizedQuery,
    openTaskDrawer,
    ragHits,
    setOpen,
    t,
    trimmedQuery,
    uiStyle.chromeLayout,
    uiStyle.widgetStyle,
  ]);

  const safeActiveIndex =
    items.length === 0 ? -1 : Math.min(activeIndex, items.length - 1);

  const groupedSections = useMemo(() => {
    const sections: Array<{
      group: SpotlightGroupKey;
      entries: Array<{ item: SpotlightItem; flatIndex: number }>;
    }> = [];

    for (const group of GROUP_ORDER) {
      const entries: Array<{ item: SpotlightItem; flatIndex: number }> = [];
      items.forEach((item, idx) => {
        if (item.group === group) {
          entries.push({ item, flatIndex: idx });
        }
      });
      if (entries.length > 0) {
        sections.push({ group, entries });
      }
    }
    return sections;
  }, [items]);

  const handleDialogKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (items.length > 0) {
        setActiveIndex((prev) => (prev + 1) % items.length);
      }
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      if (items.length > 0) {
        setActiveIndex((prev) => (prev - 1 + items.length) % items.length);
      }
      return;
    }
    if (event.key === "Enter") {
      if (safeActiveIndex >= 0 && items[safeActiveIndex]) {
        event.preventDefault();
        items[safeActiveIndex].onSelect();
      }
    }
  };

  const paletteOverlay = open ? (
    <div
      data-testid="spotlight-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-start justify-center overflow-hidden px-4 pt-[11vh]"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          setOpen(false);
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t("spotlight.dialogLabel")}
        data-testid="spotlight-dialog"
        onKeyDown={handleDialogKeyDown}
        className="ks-glass-dense flex max-h-[76vh] w-full max-w-2xl min-w-0 flex-col overflow-hidden rounded-3xl border"
      >
        <div className="flex items-center gap-3 border-b border-border/65 px-4 py-3.5">
          {isDeepSearching ? (
            <Loader2
              data-testid="spotlight-rag-searching"
              className="size-4 shrink-0 animate-spin text-primary"
            />
          ) : (
            <Search className="size-4 shrink-0 text-primary" />
          )}
          <input
            ref={inputRef}
            type="text"
            value={query}
            data-testid="spotlight-search-input"
            aria-label={t("spotlight.dialogLabel")}
            placeholder={t("spotlight.inputPlaceholder")}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
            }}
            className="min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
          />
          <button
            type="button"
            aria-label={t("common.close")}
            data-testid="spotlight-close-btn"
            onClick={() => setOpen(false)}
            className="ks-glass-surface inline-flex size-7 shrink-0 items-center justify-center rounded-lg border text-muted-foreground transition-colors hover:text-foreground"
          >
            <X className="size-3.5" />
          </button>
        </div>

        <div
          role="listbox"
          aria-label={t("spotlight.dialogLabel")}
          data-testid="spotlight-results"
          className="ks-scroll-stable min-h-0 flex-1 space-y-3 overflow-y-auto p-3"
        >
          {groupedSections.length === 0 ? (
            <div
              data-testid="spotlight-empty"
              className="py-10 text-center text-xs text-muted-foreground"
            >
              {isDeepSearching ? t("spotlight.rag.searching") : t("spotlight.empty")}
            </div>
          ) : (
            groupedSections.map(({ group, entries }) => (
              <div key={group} className="space-y-1">
                <div className="flex items-center justify-between px-2.5 py-1 text-[11px] font-semibold tracking-wide text-muted-foreground">
                  <span>{t(`spotlight.groups.${group}`)}</span>
                  {group === "rag" && isDeepSearching && (
                    <span className="font-normal text-primary/80">
                      {t("spotlight.rag.searching")}
                    </span>
                  )}
                </div>
                {entries.map(({ item, flatIndex }) => {
                  const Icon = item.icon;
                  const isActive = flatIndex === safeActiveIndex;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      data-testid={item.testId}
                      onMouseEnter={() => setActiveIndex(flatIndex)}
                      onClick={() => item.onSelect()}
                      className={cn(
                        "flex w-full min-w-0 items-center justify-between gap-3 rounded-xl border px-3 py-2 text-left text-xs transition-colors",
                        isActive
                          ? "ks-glass-pill border-primary/50 text-foreground"
                          : "border-transparent text-foreground/90 hover:bg-accent/50",
                      )}
                    >
                      <span className="flex min-w-0 flex-1 items-center gap-2.5">
                        <span
                          className={cn(
                            "inline-flex size-7 shrink-0 items-center justify-center rounded-lg border",
                            isActive
                              ? "border-primary/40 bg-primary/15 text-primary"
                              : "border-border/60 bg-muted/45 text-muted-foreground",
                          )}
                        >
                          <Icon className="size-3.5" />
                        </span>
                        {item.snippet ? (
                          <span className="min-w-0 flex-1">
                            <span className="block truncate font-medium">{item.label}</span>
                            <span className="mt-0.5 line-clamp-2 block text-[11px] font-normal text-muted-foreground">
                              {item.snippet}
                            </span>
                          </span>
                        ) : (
                          <span className="truncate font-medium">{item.label}</span>
                        )}
                      </span>
                      <span className="flex shrink-0 items-center gap-2 text-[11px] text-muted-foreground">
                        {item.subtitle && (
                          <span className="max-w-44 truncate">{item.subtitle}</span>
                        )}
                        {isActive && <CornerDownLeft className="size-3 text-primary" />}
                      </span>
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>

        <div className="flex items-center justify-between gap-2 border-t border-border/60 px-4 py-2 text-[11px] text-muted-foreground">
          <span className="truncate">
            {trimmedQuery.length < 2 && !isTypedHttpUrl
              ? `${t("spotlight.footerHint")} · ${t("spotlight.rag.hint")}`
              : t("spotlight.footerHint")}
          </span>
          <kbd className="ks-glass-surface shrink-0 rounded-md border px-1.5 py-0.5 font-mono text-[10px]">
            Ctrl+K
          </kbd>
        </div>
      </div>
    </div>
  ) : null;

  return (
    <>
      {paletteOverlay &&
      typeof document !== "undefined" &&
      document.body
        ? createPortal(paletteOverlay, document.body)
        : paletteOverlay}
      <QuickClipModal
        isOpen={clipOpen}
        onClose={() => setClipOpen(false)}
      />
    </>
  );
}
