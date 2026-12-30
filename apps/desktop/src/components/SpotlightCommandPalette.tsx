import { StudyLabel } from "@/components/StudyLabel";
import {
  type ComponentType,
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  BookOpen,
  BookOpenCheck,
  CalendarCheck,
  CornerDownLeft,
  Eye,
  FileText,
  FlaskConical,
  Globe,
  Home,
  LayoutGrid,
  ListChecks,
  Loader2,
  NotebookPen,
  PanelTop,
  Puzzle,
  Scissors,
  Search,
  Settings,
  Sparkles,
  SunMoon,
  UserRound,
  X,
} from "lucide-react";
import { localizedSkillText, useSkillCatalog } from "@/features/skills/useSkillCatalog";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { reconcileIncompatiblePresetPatch, useAppearance } from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { QuickClipModal } from "@/components/QuickClipModal";
import type { SkillView } from "@/lib/ipc";
import { pastedUrl, useLearningSearch } from "@/features/search/useLearningSearch";
import { SearchSnippet } from "@/features/search/SearchSnippet";
import { isImeComposing } from "@/lib/learningShortcuts";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  toggleChromeLayout,
  toggleWidgetStyle,
  toggleZenPeek,
  useUiStyleStore,
} from "@/stores/uiStyleStore";

export const QUICK_CLIP_PREFILL_EVENT = "knowstar:quick-clip-prefill";

const resultKinds = {
  course: ["courses", BookOpen],
  material: ["materials", FileText],
  plan: ["plans", CalendarCheck],
  note: ["notes", NotebookPen],
  rag: ["rag", Sparkles],
  artifact: ["artifacts", BookOpenCheck],
  mistake: ["mistakes", AlertTriangle],
} as const;

type SpotlightGroupKey =
  | "actions"
  | "navigation"
  | "courses"
  | "materials"
  | "plans"
  | "notes"
  | "rag"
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

const ROUTE_ENTRIES = [
  { key: "home", to: "/", icon: Home, keywords: "home dashboard index" },
  { key: "courses", to: "/courses", icon: BookOpen, keywords: "courses class syllabus" },
  { key: "files", to: "/files", icon: FileText, keywords: "standalone files single pdf pptx" },
  { key: "notes", to: "/notes", icon: NotebookPen, keywords: "notes notebook 随手记 笔记" },
  {
    key: "reviewStudio",
    to: "/review-studio",
    icon: BookOpenCheck,
    keywords: "review studio exam guide summary",
  },
  { key: "plans", to: "/plans", icon: CalendarCheck, keywords: "study plans schedule deadline" },
  { key: "skills", to: "/skills", icon: Puzzle, keywords: "skills workflow custom prompt" },
  {
    key: "playground",
    labelKey: "nav.spaces.aiAssistant",
    to: "/playground",
    icon: FlaskConical,
    keywords: "model playground chat llm rag 对话 问答",
  },
  { key: "profile", labelKey: "profile.title", to: "/profile", icon: UserRound, keywords: "profile 个人中心 成长报告" },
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
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const listId = useId();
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
  const [composing, setComposing] = useState(false);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [clipOpen, setClipOpen] = useState(false);
  const [pendingPrefillUrl, setPendingPrefillUrl] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const retryRef = useRef<HTMLButtonElement>(null);
  const selectedRef = useRef<HTMLButtonElement>(null);
  const openRef = useRef(open);
  const setOpenRef = useRef(setOpen);

  useEffect(() => {
    openRef.current = open;
    setOpenRef.current = setOpen;
  }, [open, setOpen]);

  // Register global Ctrl+K / Cmd+K shortcut once on mount (never re-attach on renders/typing).
  useEffect(() => {
    const handleGlobalKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeComposing(event)) return;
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

  useLayoutEffect(() => {
    if (!open) {
      setQuery("");
      setComposing(false);
      setActiveId(null);
      return;
    }
    const previous = document.activeElement;
    // A busy import can delay the next frame. Receive Escape and typing as
    // soon as the dialog mounts, before the first paint.
    const dialog = inputRef.current?.closest('[role="dialog"]');
    inputRef.current?.focus({ preventScroll: true });
    return () => {
      if ((document.activeElement === document.body || dialog?.contains(document.activeElement)) &&
          previous instanceof HTMLElement && previous.isConnected) {
        previous.focus({ preventScroll: true });
      }
    };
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
  const isTypedHttpUrl = Boolean(pastedUrl(trimmedQuery));
  const search = useLearningSearch({ query, enabled: open && !composing });
  const { results, deep: deepSearchEnabled } = search;
  const skillsQuery = useSkillCatalog(deepSearchEnabled);

  const matchedSkills = useMemo<SkillView[]>(() => {
    if (!deepSearchEnabled) return [];
    return (skillsQuery.data ?? [])
      .filter((skill) => {
        const names = Object.values(skill.name ?? {}).join(" ");
        const descs = Object.values(skill.description ?? {}).join(" ");
        const hay = `${skill.id} ${skill.stage} ${names} ${descs}`.toLowerCase();
        return hay.includes(normalizedQuery);
      })
      .slice(0, 6);
  }, [deepSearchEnabled, normalizedQuery, skillsQuery.data]);

  const isDeepSearching = search.searching || (deepSearchEnabled && skillsQuery.isFetching);
  const failedSources = [
    ...search.failedSources,
    ...(deepSearchEnabled && skillsQuery.isError && !skillsQuery.isFetching ? [skillsQuery] : []),
  ];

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
      const label = t("labelKey" in entry ? entry.labelKey : `nav.${entry.key}`);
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

    for (const item of results) {
      const [group, icon] = resultKinds[item.kind];
      const id = item.kind + "-" + item.id;
      result.push({
        id, group, icon, testId: "spotlight-" + id,
        label: item.title, subtitle: item.subtitle ?? undefined, snippet: item.snippet,
        keywords: item.title,
        onSelect: () => {
          setOpen(false);
          navigate(item.to);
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
    results,
    handleTogglePolarity,
    i18n.language,
    isTypedHttpUrl,
    launchQuickClip,
    matchedSkills,
    navigate,
    normalizedQuery,
    openTaskDrawer,
    setOpen,
    t,
    trimmedQuery,
    uiStyle.chromeLayout,
    uiStyle.widgetStyle,
  ]);

  // Results arrive independently. Keep the chosen destination when a group is inserted above it.
  const safeActiveIndex = items.length ? Math.max(0, items.findIndex(item => item.id === activeId)) : -1;
  const selectedId = items[safeActiveIndex]?.id;
  useEffect(() => {
    if (open) selectedRef.current?.scrollIntoView({ block: "nearest" });
  }, [open, selectedId, safeActiveIndex, trimmedQuery]);

  const groupedSections = useMemo(() => {
    const sections: Array<{
      group: SpotlightGroupKey;
      entries: Array<{ item: SpotlightItem; flatIndex: number }>;
    }> = [];

    // Use exactly the same order for keyboard navigation and the visible groups.
    for (const group of new Set(items.map(item => item.group))) {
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
    if (event.defaultPrevented || composing || isImeComposing(event.nativeEvent)) return;
    if (event.key === "Tab") {
      event.preventDefault();
      const controls = [inputRef.current, closeRef.current, retryRef.current].filter(Boolean);
      const current = controls.findIndex(control => event.target === control);
      controls[(current + (event.shiftKey ? -1 : 1) + controls.length) % controls.length]?.focus();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      return;
    }
    if (event.target !== inputRef.current && event.target !== event.currentTarget) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (items.length > 0) {
        const step = event.key === "ArrowDown" ? 1 : -1;
        setActiveId(items[(safeActiveIndex + step + items.length) % items.length].id);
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
            role="combobox"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={selectedId ? `${listId}-${safeActiveIndex}` : undefined}
            aria-autocomplete="list"
            value={query}
            data-testid="spotlight-search-input"
            aria-label={t("spotlight.dialogLabel")}
            placeholder={t("spotlight.inputPlaceholder")}
            onCompositionStart={() => setComposing(true)}
            onCompositionEnd={() => setComposing(false)}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveId(null);
            }}
            className="min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
          />
          <button
            ref={closeRef}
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
          id={listId}
          aria-busy={isDeepSearching}
          aria-label={t("spotlight.dialogLabel")}
          data-testid="spotlight-results"
          className="ks-scroll-stable min-h-0 flex-1 space-y-3 overflow-y-auto p-3"
        >
          {groupedSections.length === 0 ? (
            <div
              data-testid="spotlight-empty"
              className="py-10 text-center text-xs text-muted-foreground"
            >
              {isDeepSearching ? t("spotlight.rag.searching") : failedSources.length ? null : t("spotlight.empty")}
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
                      id={`${listId}-${flatIndex}`}
                      ref={isActive ? selectedRef : undefined}
                      tabIndex={-1}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      data-testid={item.testId}
                      onMouseMove={() => setActiveId(item.id)}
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
                            <span className="block truncate font-medium"><StudyLabel text={item.label} /></span>
                            <span className="mt-0.5 line-clamp-2 text-xs font-normal text-muted-foreground">
                              <SearchSnippet text={item.snippet} query={trimmedQuery} />
                            </span>
                          </span>
                        ) : (
                          <span className="truncate font-medium">
                            {item.group === "mistakes" || item.group === "artifacts"
                              ? <StudyLabel text={item.label} /> : item.label}
                          </span>
                        )}
                      </span>
                      <span className="flex shrink-0 items-center gap-2 text-[11px] text-muted-foreground">
                        {item.subtitle && (
                          <span className="max-w-44 truncate">
                            {item.group === "mistakes" ? <StudyLabel text={item.subtitle} /> : item.subtitle}
                          </span>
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

        {failedSources.length > 0 && (
          <div role="status" className="flex items-center justify-between gap-2 border-t px-4 py-2 text-xs">
            <span>{t("spotlight.partialError")}</span>
            <button
              ref={retryRef}
              type="button"
              className="shrink-0 font-medium text-primary-text hover:underline"
              onClick={() => {
                inputRef.current?.focus();
                for (const source of failedSources) void source.refetch();
              }}
            >
              {t("common.retry")}
            </button>
          </div>
        )}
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
