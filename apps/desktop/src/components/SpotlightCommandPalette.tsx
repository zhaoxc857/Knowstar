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
  BookOpen,
  BookOpenCheck,
  CalendarCheck,
  CornerDownLeft,
  Eye,
  FileText,
  FlaskConical,
  Globe,
  GraduationCap,
  Home,
  LayoutGrid,
  ListChecks,
  PanelTop,
  Puzzle,
  Scissors,
  Search,
  Settings,
  SunMoon,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { reconcileIncompatiblePresetPatch, useAppearance } from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { QuickClipModal } from "@/components/QuickClipModal";
import { api, type Course, type Material } from "@/lib/ipc";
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

type SpotlightGroupKey = "actions" | "navigation" | "courses" | "materials";

interface SpotlightItem {
  id: string;
  testId: string;
  group: SpotlightGroupKey;
  label: string;
  subtitle?: string;
  keywords: string;
  icon: ComponentType<{ className?: string }>;
  onSelect: () => void;
}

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

export interface SpotlightCommandPaletteProps {
  isOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}

export function SpotlightCommandPalette({
  isOpen: controlledOpen,
  onOpenChange,
}: SpotlightCommandPaletteProps = {}) {
  const { t } = useTranslation();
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
  const [activeIndex, setActiveIndex] = useState(0);
  const [clipOpen, setClipOpen] = useState(false);
  const [pendingPrefillUrl, setPendingPrefillUrl] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const handleGlobalKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOpen(!open);
      }
    };
    window.addEventListener("keydown", handleGlobalKeyDown);
    return () => window.removeEventListener("keydown", handleGlobalKeyDown);
  });

  useEffect(() => {
    if (!open) {
      setQuery("");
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

  const trimmedQuery = query.trim();
  const normalizedQuery = trimmedQuery.toLowerCase();
  const isTypedHttpUrl = HTTP_URL_PATTERN.test(trimmedQuery);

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
      .filter((c) =>
        matchesQuery(`${c.title} ${c.description ?? ""}`),
      )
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
      .filter((m) =>
        matchesQuery(`${m.title} ${m.kind} ${m.filePath}`),
      )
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

    return result;
  }, [
    allCourses,
    allMaterials,
    handleTogglePolarity,
    isTypedHttpUrl,
    launchQuickClip,
    navigate,
    normalizedQuery,
    openTaskDrawer,
    setOpen,
    t,
    trimmedQuery,
    uiStyle.chromeLayout,
    uiStyle.widgetStyle,
  ]);

  const safeActiveIndex =
    items.length === 0 ? -1 : Math.min(activeIndex, items.length - 1);

  const groupedSections = useMemo(() => {
    const order: SpotlightGroupKey[] = [
      "actions",
      "navigation",
      "courses",
      "materials",
    ];
    const sections: Array<{
      group: SpotlightGroupKey;
      entries: Array<{ item: SpotlightItem; flatIndex: number }>;
    }> = [];

    for (const group of order) {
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
          <Search className="size-4 shrink-0 text-primary" />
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
              {t("spotlight.empty")}
            </div>
          ) : (
            groupedSections.map(({ group, entries }) => (
              <div key={group} className="space-y-1">
                <div className="px-2.5 py-1 text-[11px] font-semibold tracking-wide text-muted-foreground">
                  {t(`spotlight.groups.${group}`)}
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
                      <span className="flex min-w-0 items-center gap-2.5">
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
                        <span className="truncate font-medium">{item.label}</span>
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

        <div className="flex items-center justify-between border-t border-border/60 px-4 py-2 text-[11px] text-muted-foreground">
          <span>{t("spotlight.footerHint")}</span>
          <kbd className="ks-glass-surface rounded-md border px-1.5 py-0.5 font-mono text-[10px]">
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
