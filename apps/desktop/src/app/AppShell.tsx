import { useEffect, useState, useSyncExternalStore } from "react";
import {
  ArrowUpCircle,
  BookOpen,
  BookOpenCheck,
  CalendarCheck,
  Coffee,
  ChevronDown,
  ChevronRight,
  Eye,
  EyeOff,
  FileText,
  GraduationCap,
  Home,
  Languages,
  Layers,
  ListChecks,
  Loader2,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
  Puzzle,
  Search,
  Settings,
  Sparkles,
  Sun,
  Timer,
  X,
} from "lucide-react";
import { showPomodoroWindow } from "@/features/pomodoro/pomodoroWindow";
import { NavLink, Outlet, useLocation, useMatch } from "react-router";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useStore } from "zustand";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { AppearanceProvider } from "@/app/AppearanceProvider";
import { preloadRouteForPathname } from "@/app/router";
import { reconcileIncompatiblePresetPatch, useAppearance } from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { AppUpdateModal, sanitizeCachedUpdateResult } from "@/components/AppUpdateSection";
import { BrandLogo } from "@/components/BrandLogo";
import { ModelQuotaCard } from "@/components/ModelQuotaCard";
import { QuickAppearancePopover } from "@/components/QuickAppearancePopover";
import { SpotlightCommandPalette } from "@/components/SpotlightCommandPalette";
import { TaskDrawer } from "@/components/TaskDrawer";
import { OnboardingModal, OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
import { TutorDrawer } from "@/features/tutor/TutorDrawer";
import { Button } from "@/components/ui/button";
import { api, isProviderReady } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { MAX_TUTOR_PANEL_WIDTH, MIN_TUTOR_PANEL_WIDTH, useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import {
  setZenPeek,
  toggleZenPeek,
  usePomodoroCountdown,
  useUiStyleStore,
} from "@/stores/uiStyleStore";

const SIDEBAR_COLLAPSED_KEY = "knowstar.sidebarCollapsed";
const LEARNING_SUBNAV_OPEN_KEY = "knowstar.learningSubnavOpen";

function loadSidebarCollapsed(): boolean {
  try {
    return (
      typeof window !== "undefined" &&
      window.localStorage?.getItem(SIDEBAR_COLLAPSED_KEY) === "true"
    );
  } catch {
    return false;
  }
}

function loadLearningSubnavOpen(): boolean {
  try {
    if (typeof window === "undefined") return true;
    const raw = window.localStorage?.getItem(LEARNING_SUBNAV_OPEN_KEY);
    return raw === null ? true : raw !== "false";
  } catch {
    return true;
  }
}

function isLearningHubPath(pathname: string): boolean {
  return (
    pathname.startsWith("/courses") ||
    pathname.startsWith("/files") ||
    pathname.startsWith("/review-studio") ||
    pathname.startsWith("/plans") ||
    pathname.startsWith("/reader") ||
    pathname.startsWith("/artifacts")
  );
}

const LEARNING_SUBLINKS = [
  { to: "/courses", key: "courses", icon: BookOpen },
  { to: "/files", key: "files", icon: FileText },
  { to: "/review-studio", key: "reviewStudio", icon: BookOpenCheck },
  { to: "/plans", key: "plans", icon: CalendarCheck },
] as const;

type TopSpaceId = "home" | "learning" | "research" | "assistant" | "extensions";

const PRIMARY_SPACES: ReadonlyArray<{
  key: TopSpaceId;
  to: string;
  labelKey: `nav.spaces.${"home" | "learningHub" | "research" | "aiAssistant" | "extensions"}`;
  ariaLabelKey?: "nav.playground" | "nav.skills";
  icon: typeof Home;
  end?: boolean;
}> = [
  { key: "home", to: "/", labelKey: "nav.spaces.home", icon: Home, end: true },
  { key: "learning", to: "/courses", labelKey: "nav.spaces.learningHub", icon: Layers },
  { key: "research", to: "/research", labelKey: "nav.spaces.research", icon: GraduationCap },
  {
    key: "assistant",
    to: "/playground",
    labelKey: "nav.spaces.aiAssistant",
    ariaLabelKey: "nav.playground",
    icon: Sparkles,
  },
  {
    key: "extensions",
    to: "/skills",
    labelKey: "nav.spaces.extensions",
    ariaLabelKey: "nav.skills",
    icon: Puzzle,
  },
] as const;

function subscribeToResize(onResize: () => void) {
  window.addEventListener("resize", onResize);
  return () => window.removeEventListener("resize", onResize);
}

const viewportWidth = () => window.innerWidth;

export function AppShell() {
  const { t } = useTranslation();
  const location = useLocation();
  const { settings, update, resolvedTheme } = useSettings();
  const { appearance, updateAppearance } = useAppearance();
  const uiStyle = useUiStyleStore();
  const pomodoroCountdown = usePomodoroCountdown();
  const isReader = Boolean(useMatch("/reader/*"));
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const taskDrawerOpen = useTaskDrawerStore((s) => s.isOpen);
  const tutorDrawerOpen = useTutorDrawerStore((s) => s.isOpen);
  const toggleTutor = useTutorDrawerStore((s) => s.toggleTutor);
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(loadSidebarCollapsed);
  const width = useSyncExternalStore(subscribeToResize, viewportWidth);
  // A temporary icon rail leaves the saved navigation preference intact.
  const compactDock = tutorDrawerOpen && width < 1280;
  const [expandInDock, setExpandInDock] = useState(false);
  const collapsed = compactDock ? !expandInDock : sidebarCollapsed;
  const shellWidth = (collapsed ? 64 : 224) + (uiStyle.chromeLayout === "floating" ? 40 : 0);
  const tutorMaxWidth = Math.max(
    MIN_TUTOR_PANEL_WIDTH,
    Math.min(MAX_TUTOR_PANEL_WIDTH, Math.floor(width * 0.46), width - shellWidth - 540),
  );
  const [learningSubnavOpen, setLearningSubnavOpen] = useState<boolean>(loadLearningSubnavOpen);
  const [spotlightOpen, setSpotlightOpen] = useState(false);
  const [manualOnboardingOpen, setManualOnboardingOpen] = useState(false);
  const [autoOnboardingActive, setAutoOnboardingActive] = useState(false);
  const [dismissedAutoOnboarding, setDismissedAutoOnboarding] = useState(false);
  const [updateModalOpen, setUpdateModalOpen] = useState(false);
  const [dismissedUpdateVersion, setDismissedUpdateVersion] = useState<string | null>(null);

  const providersQuery = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
  });

  const updateQuery = useQuery({
    queryKey: ["appUpdateCheck"],
    queryFn: async () => sanitizeCachedUpdateResult(await api.appCheckUpdate()),
    staleTime: 60 * 60 * 1000,
    retry: false,
    refetchOnWindowFocus: false,
  });

  useEffect(() => {
    const onOpenOnboarding = () => setManualOnboardingOpen(true);
    window.addEventListener(OPEN_ONBOARDING_EVENT, onOpenOnboarding);
    return () => window.removeEventListener(OPEN_ONBOARDING_EVENT, onOpenOnboarding);
  }, []);

  const shouldAutoOpenOnboarding =
    settings?.onboardingCompleted === false &&
    providersQuery.isSuccess &&
    !providersQuery.data.some((p) => isProviderReady(p));

  useEffect(() => {
    if (shouldAutoOpenOnboarding && !dismissedAutoOnboarding) {
      setAutoOnboardingActive(true);
    }
  }, [dismissedAutoOnboarding, shouldAutoOpenOnboarding]);

  const onboardingOpen = manualOnboardingOpen || autoOnboardingActive;
  const isFloatingChrome = uiStyle.chromeLayout === "floating";
  const zenPeek = uiStyle.zenPeek;

  useEffect(() => {
    if (!zenPeek) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (
        spotlightOpen ||
        taskDrawerOpen ||
        tutorDrawerOpen ||
        onboardingOpen ||
        updateModalOpen
      ) {
        return;
      }
      if (
        typeof document !== "undefined" &&
        document.querySelector('[role="dialog"], [aria-modal="true"]') !== null
      ) {
        return;
      }
      event.preventDefault();
      setZenPeek(false);
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    onboardingOpen,
    spotlightOpen,
    taskDrawerOpen,
    tutorDrawerOpen,
    updateModalOpen,
    zenPeek,
  ]);

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
  });
  const pendingImports = useStore(materialImportQueue(useQueryClient()).batches, (batches) =>
    batches.filter((batch) => batch.state !== "completed").length,
  );
  const activeTaskCount = pendingImports + (tasksQuery.data ?? []).filter(
    (task) =>
      task.status === "running" ||
      task.status === "paused" ||
      task.status === "queued" ||
      task.status === "awaiting_approval",
  ).length;

  const toggleCollapsed = () => {
    if (compactDock) {
      setExpandInDock(!expandInDock);
      return;
    }
    setSidebarCollapsed((prev) => {
      const next = !prev;
      try {
        window.localStorage?.setItem(SIDEBAR_COLLAPSED_KEY, next ? "true" : "false");
      } catch {
        // ignore storage errors
      }
      return next;
    });
  };

  const toggleLearningSubnav = () => {
    setLearningSubnavOpen((prev) => {
      const next = !prev;
      try {
        window.localStorage?.setItem(LEARNING_SUBNAV_OPEN_KEY, next ? "true" : "false");
      } catch {
        // ignore storage errors
      }
      return next;
    });
  };

  const handleToggleTheme = () => {
    const nextTheme = resolvedTheme === "dark" ? "light" : "dark";
    update({ theme: nextTheme });
    const patch = reconcileIncompatiblePresetPatch(appearance, nextTheme);
    if (patch) {
      updateAppearance(patch);
    }
  };

  const inLearningHub = isLearningHubPath(location.pathname);

  const activeNav = (() => {
    const p = location.pathname;
    if (p === "/") {
      return { label: t("nav.spaces.home"), subLabel: null as string | null, icon: Home };
    }
    if (p.startsWith("/courses")) {
      return { label: t("nav.spaces.learningHub"), subLabel: t("nav.courses"), icon: BookOpen };
    }
    if (p.startsWith("/files") || p.startsWith("/reader") || p.startsWith("/artifacts")) {
      return { label: t("nav.spaces.learningHub"), subLabel: t("nav.files"), icon: FileText };
    }
    if (p.startsWith("/review-studio")) {
      return {
        label: t("nav.spaces.learningHub"),
        subLabel: t("nav.reviewStudio"),
        icon: BookOpenCheck,
      };
    }
    if (p.startsWith("/plans")) {
      return { label: t("nav.spaces.learningHub"), subLabel: t("nav.plans"), icon: CalendarCheck };
    }
    if (p.startsWith("/research")) {
      return { label: t("nav.spaces.research"), subLabel: null, icon: GraduationCap };
    }
    if (p.startsWith("/skills")) {
      return { label: t("nav.spaces.extensions"), subLabel: null, icon: Puzzle };
    }
    if (p.startsWith("/playground")) {
      return { label: t("nav.spaces.aiAssistant"), subLabel: null, icon: Sparkles };
    }
    if (p.startsWith("/settings")) {
      return { label: t("nav.settings"), subLabel: null, icon: Settings };
    }
    return { label: t("nav.spaces.home"), subLabel: null, icon: Home };
  })();
  const ActiveSectionIcon = activeNav.icon;

  const navItem = ({ isActive }: { isActive: boolean }) =>
    cn(
      "flex items-center rounded-xl text-sm transition-all",
      collapsed ? "justify-center px-2 py-2" : "gap-3 px-3 py-2",
      isActive
        ? "ks-glass-pill border font-medium text-foreground"
        : "text-muted-foreground hover:bg-accent/55 hover:text-foreground",
    );

  const subNavItem = (isActive: boolean) =>
    cn(
      "flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs transition-all",
      isActive
        ? "bg-primary/12 font-medium text-foreground"
        : "text-muted-foreground hover:bg-accent/55 hover:text-foreground",
    );

  return (
    <div
      className={cn(
        "relative flex h-full w-full overflow-hidden",
        isFloatingChrome && "gap-2.5 p-2.5",
      )}
    >
      <AppearanceProvider />
      <aside
        data-testid="app-sidebar"
        data-collapsed={collapsed ? "true" : "false"}
        data-chrome-layout={uiStyle.chromeLayout}
        className={cn(
          "relative z-20 flex shrink-0 flex-col",
          !compactDock && "transition-[width] duration-200",
          isFloatingChrome
            ? "ks-glass-chrome rounded-2xl border"
            : "ks-glass-sidebar border-r",
          collapsed ? "w-16 p-2" : "w-56 p-3",
        )}
      >
        <div
          className={cn(
            "mb-4 flex items-center pt-1",
            collapsed ? "flex-col gap-2" : "justify-between gap-2 px-1",
          )}
        >
          <BrandLogo
            size="md"
            showWordmark={!collapsed}
            subtitle={collapsed ? undefined : t("app.shortTagline")}
            className={collapsed ? "" : "min-w-0 flex-1"}
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            data-testid="sidebar-collapse-toggle"
            aria-label={collapsed ? t("sidebar.expand") : t("sidebar.collapse")}
            title={collapsed ? t("sidebar.expand") : t("sidebar.collapse")}
            onClick={toggleCollapsed}
            className="size-7 shrink-0 text-muted-foreground hover:text-foreground"
          >
            {collapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
          </Button>
        </div>

        <nav
          data-testid="sidebar-primary-nav"
          className="flex min-h-0 flex-1 flex-col gap-1 overflow-x-hidden overflow-y-auto pr-0.5"
        >
          {PRIMARY_SPACES.map((space) => {
            const Icon = space.icon;
            const visibleLabel = t(space.labelKey);

            if (space.key === "learning") {
              return (
                <div key={space.key} data-testid="nav-group-learning" className="flex flex-col gap-0.5">
                  <div className="flex items-center gap-0.5">
                    <NavLink
                      to={space.to}
                      data-testid="nav-space-learning"
                      data-active={inLearningHub ? "true" : "false"}
                      title={collapsed ? visibleLabel : undefined}
                      onMouseEnter={() => {
                        void preloadRouteForPathname(space.to).catch(() => {});
                      }}
                      onFocus={() => {
                        void preloadRouteForPathname(space.to).catch(() => {});
                      }}
                      className={() =>
                        cn(navItem({ isActive: inLearningHub }), "min-w-0 flex-1")
                      }
                    >
                      <Icon className="size-4 shrink-0" />
                      <span className={collapsed ? "sr-only" : "truncate"}>{visibleLabel}</span>
                    </NavLink>
                    {!collapsed && (
                      <button
                        type="button"
                        data-testid="nav-learning-subnav-toggle"
                        aria-expanded={learningSubnavOpen}
                        aria-label={t("nav.spaces.toggleLearningSubnav")}
                        title={t("nav.spaces.toggleLearningSubnav")}
                        onClick={toggleLearningSubnav}
                        className="inline-flex size-7 shrink-0 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-accent/55 hover:text-foreground"
                      >
                        {learningSubnavOpen ? (
                          <ChevronDown className="size-3.5" />
                        ) : (
                          <ChevronRight className="size-3.5" />
                        )}
                      </button>
                    )}
                  </div>

                  {!collapsed && learningSubnavOpen && (
                    <div
                      data-testid="nav-learning-sublinks"
                      className="ml-4 flex flex-col gap-0.5 border-l border-border/60 py-0.5 pl-2.5"
                    >
                      {LEARNING_SUBLINKS.map(({ to, key, icon: SubIcon }) => {
                        const isSubActive =
                          key === "files"
                            ? location.pathname.startsWith("/files") ||
                              location.pathname.startsWith("/reader") ||
                              location.pathname.startsWith("/artifacts")
                            : location.pathname.startsWith(to);
                        return (
                          <NavLink
                            key={key}
                            to={to}
                            data-testid={`nav-sublink-${key}`}
                            onMouseEnter={() => {
                              void preloadRouteForPathname(to).catch(() => {});
                            }}
                            onFocus={() => {
                              void preloadRouteForPathname(to).catch(() => {});
                            }}
                            className={() => subNavItem(isSubActive)}
                          >
                            <SubIcon className="size-3.5 shrink-0" />
                            <span className="truncate">{t(`nav.${key}`)}</span>
                          </NavLink>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            }

            return (
              <NavLink
                key={space.key}
                to={space.to}
                end={Boolean(space.end)}
                data-testid={`nav-space-${space.key}`}
                aria-label={space.ariaLabelKey ? t(space.ariaLabelKey) : undefined}
                title={collapsed ? visibleLabel : undefined}
                onMouseEnter={() => {
                  void preloadRouteForPathname(space.to).catch(() => {});
                }}
                onFocus={() => {
                  void preloadRouteForPathname(space.to).catch(() => {});
                }}
                className={navItem}
              >
                <Icon className="size-4 shrink-0" />
                <span className={collapsed ? "sr-only" : "truncate"}>{visibleLabel}</span>
              </NavLink>
            );
          })}
        </nav>

        <div className="mt-2 mb-2 shrink-0">
          <button
            type="button"
            data-testid="sidebar-tasks-trigger"
            title={collapsed ? t("tasks.sidebarButton") : undefined}
            onClick={() => openDrawer()}
            className={cn(
              "ks-glass-surface relative flex w-full items-center rounded-xl border text-sm text-foreground transition-colors hover:bg-accent/65",
              collapsed ? "justify-center px-2 py-2" : "justify-between gap-2 px-3 py-2",
            )}
          >
            <span className={cn("flex items-center", collapsed ? "justify-center" : "gap-2.5")}>
              <ListChecks className="size-4 shrink-0 text-primary" />
              <span className={collapsed ? "sr-only" : undefined}>{t("tasks.sidebarButton")}</span>
            </span>
            {activeTaskCount > 0 && (
              <span
                data-testid="sidebar-tasks-badge"
                className={cn(
                  "inline-flex min-w-5 items-center justify-center rounded-full bg-primary px-1.5 py-0.5 text-[11px] font-medium text-primary-foreground",
                  collapsed && "absolute -top-1 -right-1 min-w-4 px-1 py-0 text-[10px]",
                )}
              >
                {activeTaskCount}
              </span>
            )}
          </button>
        </div>

        {updateQuery.data?.status === "available" &&
          updateQuery.data.latestVersion &&
          dismissedUpdateVersion !== updateQuery.data.latestVersion && (
            <div className="mb-2 shrink-0">
              <div
                className={cn(
                  "flex items-center rounded-xl border border-emerald-500/40 bg-emerald-500/12 text-xs text-emerald-800 dark:text-emerald-200",
                  collapsed ? "justify-center p-1" : "justify-between gap-1 px-2 py-1.5",
                )}
              >
                <button
                  type="button"
                  data-testid="sidebar-update-pill"
                  title={t("settings.sidebarUpdatePill", {
                    version: updateQuery.data.latestVersion,
                  })}
                  onClick={() => setUpdateModalOpen(true)}
                  className={cn(
                    "relative flex min-w-0 flex-1 items-center text-left font-medium transition-opacity hover:opacity-85",
                    collapsed ? "justify-center p-1" : "gap-1.5",
                  )}
                >
                  <ArrowUpCircle className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <span className={collapsed ? "sr-only" : "truncate"}>
                    {t("settings.sidebarUpdatePill", {
                      version: updateQuery.data.latestVersion,
                    })}
                  </span>
                  {collapsed && (
                    <span className="absolute top-0.5 right-0.5 size-2 rounded-full bg-emerald-500" />
                  )}
                </button>
                {!collapsed && (
                  <button
                    type="button"
                    data-testid="sidebar-update-dismiss"
                    aria-label={t("common.close")}
                    onClick={() => setDismissedUpdateVersion(updateQuery.data?.latestVersion ?? null)}
                    className="rounded p-0.5 text-emerald-700/75 hover:bg-emerald-500/20 hover:text-emerald-900 dark:text-emerald-300/75 dark:hover:text-emerald-100"
                  >
                    <X className="size-3" />
                  </button>
                )}
              </div>
            </div>
          )}

        <ModelQuotaCard compact={collapsed} mainProviderId={settings?.roles?.main?.providerId} />

        <div
          data-testid="sidebar-footer"
          className={cn(
            "flex shrink-0 border-t border-border/70 pt-2.5",
            collapsed ? "flex-col items-center gap-1.5" : "items-center gap-1",
          )}
        >
          <NavLink
            to="/settings"
            title={collapsed ? t("nav.settings") : undefined}
            onMouseEnter={() => {
              void preloadRouteForPathname("/settings").catch(() => {});
            }}
            onFocus={() => {
              void preloadRouteForPathname("/settings").catch(() => {});
            }}
            className={(s) => cn(navItem(s), collapsed ? "w-9" : "flex-1")}
          >
            <Settings className="size-4 shrink-0" />
            <span className={collapsed ? "sr-only" : "truncate"}>{t("nav.settings")}</span>
          </NavLink>
          <Button
            variant="ghost"
            size="icon"
            title={t("common.switchLanguage")}
            disabled={!settings}
            onClick={() => update({ uiLang: settings?.uiLang === "zh-CN" ? "en-US" : "zh-CN" })}
          >
            <Languages />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            title={t("common.toggleTheme")}
            disabled={!settings}
            onClick={handleToggleTheme}
          >
            {resolvedTheme === "dark" ? <Sun /> : <Moon />}
          </Button>
        </div>
      </aside>

      <div
        className={cn(
          "relative z-10 @container/workspace flex min-w-0 flex-1 flex-col overflow-hidden",
          isFloatingChrome && "gap-2",
        )}
      >
        <header
          data-testid="app-topbar"
          data-chrome-layout={uiStyle.chromeLayout}
          className={cn(
            "relative z-30 flex shrink-0 items-center justify-between gap-3",
            isFloatingChrome
              ? "ks-glass-chrome rounded-2xl border"
              : "ks-glass-topbar",
            isReader ? "h-10 px-3" : "h-12 px-3 @min-[720px]/workspace:px-6",
          )}
        >
          <div className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
            <span className="ks-glass-surface inline-flex min-w-0 items-center gap-1.5 rounded-full border px-2.5 py-1 font-medium text-foreground">
              <ActiveSectionIcon className="size-3.5 shrink-0 text-primary" />
              <span className={cn("truncate", activeNav.subLabel && "hidden @min-[620px]/workspace:inline")}>{activeNav.label}</span>
              {activeNav.subLabel && (
                <>
                  <span aria-hidden="true" className="hidden text-muted-foreground/60 @min-[620px]/workspace:inline">/</span>
                  <span className="truncate text-muted-foreground">{activeNav.subLabel}</span>
                </>
              )}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              data-testid="topbar-spotlight-trigger"
              aria-label={t("spotlight.triggerLabel")}
              title={t("spotlight.triggerLabel")}
              onClick={() => setSpotlightOpen(true)}
              className="ks-glass-surface inline-flex h-8 items-center gap-2 rounded-full border px-3 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent/65 hover:text-foreground"
            >
              <Search className="size-3.5 text-primary" />
              <span className="hidden @min-[860px]/workspace:inline">{t("spotlight.triggerLabel")}</span>
              <kbd className="hidden rounded border border-border/70 @min-[680px]/workspace:inline bg-muted/50 px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                Ctrl+K
              </kbd>
            </button>

            {pomodoroCountdown.isRunning && (
              <button
                type="button"
                data-testid="topbar-pomodoro-pill"
                title={t("home.bento.pomodoroShowMini")}
                onClick={() => void showPomodoroWindow()}
                className="ks-glass-surface inline-flex h-8 items-center gap-1.5 rounded-full border border-amber-500/35 bg-amber-500/10 px-2.5 text-xs font-semibold text-amber-700 transition-colors hover:bg-amber-500/20 dark:text-amber-300"
              >
                {pomodoroCountdown.pomodoro.phase === "break" ? (
                  <Coffee className="size-3.5" />
                ) : (
                  <Timer className="size-3.5 text-amber-500" />
                )}
                <span className="font-mono tabular-nums">
                  {pomodoroCountdown.formattedClock}
                </span>
              </button>
            )}

            {activeTaskCount > 0 && (
              <button
                type="button"
                data-testid="topbar-tasks-trigger"
                title={t("tasks.sidebarButton")}
                onClick={() => openDrawer()}
                className="ks-glass-surface inline-flex h-8 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium text-primary transition-colors hover:bg-accent/65"
              >
                <Loader2 className="size-3.5 animate-spin" />
                <span className="sr-only @min-[940px]/workspace:not-sr-only">{t("tasks.sidebarButton")}</span>
                <span className="inline-flex min-w-4 items-center justify-center rounded-full bg-primary px-1.5 py-0.2 text-[10px] font-semibold text-primary-foreground">
                  {activeTaskCount}
                </span>
              </button>
            )}

            <button
              type="button"
              data-testid="topbar-zen-peek-btn"
              aria-pressed={zenPeek}
              aria-label={t("quickAppearance.zenPeekBtn")}
              title={
                zenPeek
                  ? t("quickAppearance.zenPeekExit")
                  : t("quickAppearance.zenPeekBtn")
              }
              onClick={() => toggleZenPeek()}
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors",
                zenPeek
                  ? "ks-glass-pill border-primary text-primary"
                  : "ks-glass-surface text-foreground hover:bg-accent/65",
              )}
            >
              <Eye className="size-3.5 text-primary" />
              <span className="hidden @min-[940px]/workspace:inline">{t("quickAppearance.zenPeekBtn")}</span>
            </button>

            <button
              type="button"
              data-testid="topbar-tutor-toggle"
              aria-pressed={tutorDrawerOpen}
              aria-label={tutorDrawerOpen ? t("tutor.collapsePanel") : t("tutor.expandPanel")}
              title={tutorDrawerOpen ? t("tutor.collapsePanel") : t("tutor.expandPanel")}
              onClick={() => toggleTutor()}
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors",
                tutorDrawerOpen
                  ? "ks-glass-pill border-primary text-primary"
                  : "ks-glass-surface text-foreground hover:bg-accent/65",
              )}
            >
              {tutorDrawerOpen ? (
                <PanelRightClose className="size-3.5 text-primary" />
              ) : (
                <PanelRightOpen className="size-3.5 text-primary" />
              )}
              <span className="hidden @min-[760px]/workspace:inline">{t("tutor.drawerTitle")}</span>
            </button>

            <QuickAppearancePopover />
          </div>
        </header>

        <main
          data-testid="app-main"
          className={cn(
            "relative min-w-0 flex-1 transition-opacity duration-300",
            isReader ? "overflow-hidden" : "ks-scroll-stable ks-scroll-stable-both overflow-y-auto",
            zenPeek && "pointer-events-none select-none opacity-0",
          )}
        >
          {isReader ? (
            <div className="h-full overflow-hidden">
              <Outlet />
            </div>
          ) : (
            <div className="mx-auto w-full min-w-0 max-w-6xl px-4 py-6">
              <Outlet />
            </div>
          )}
        </main>
      </div>

      <TutorDrawer maxWidth={tutorMaxWidth} />

      {zenPeek && (
        <div className="pointer-events-none fixed inset-x-0 bottom-6 z-40 flex justify-center px-4">
          <button
            type="button"
            data-testid="zen-peek-exit-pill"
            onClick={() => setZenPeek(false)}
            className="ks-glass-dense pointer-events-auto inline-flex items-center gap-2 rounded-full border px-4 py-2 text-xs font-medium text-foreground transition-transform hover:scale-[1.02]"
          >
            <EyeOff className="size-3.5 text-primary" />
            <span>{t("quickAppearance.zenPeekExit")}</span>
          </button>
        </div>
      )}

      <SpotlightCommandPalette
        isOpen={spotlightOpen}
        onOpenChange={setSpotlightOpen}
      />
      <TaskDrawer />
      <OnboardingModal
        isOpen={onboardingOpen}
        onClose={() => {
          setManualOnboardingOpen(false);
          setAutoOnboardingActive(false);
          setDismissedAutoOnboarding(true);
        }}
      />
      <AppUpdateModal
        isOpen={updateModalOpen}
        onClose={() => setUpdateModalOpen(false)}
        updateResult={updateQuery.data ?? null}
      />
    </div>
  );
}
