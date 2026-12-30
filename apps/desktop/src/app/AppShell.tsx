import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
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
  Home,
  Languages,
  Layers,
  ListChecks,
  Loader2,
  Moon,
  NotebookPen,
  PanelLeftClose,
  Menu,
  Pin,
  PanelRightClose,
  PanelRightOpen,
  Puzzle,
  Search,
  Settings,
  Sparkles,
  Sun,
  Timer,
  UserRound,
  X,
} from "lucide-react";
import { StudyStatus } from "@/features/studyCapture/StudyRecorder";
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
import { SidebarAvatar } from "@/features/profile/ProfileAvatar";
import { AgentReminders } from "@/features/workspaceAgent/AgentPreferences";
import { OnboardingModal, OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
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

const TutorDrawer = lazy(() =>
  import("@/features/tutor/TutorDrawer").then(({ TutorDrawer }) => ({ default: TutorDrawer })),
);

function TutorLoading({ maxWidth }: { maxWidth: number }) {
  const { t } = useTranslation();
  const width = useTutorDrawerStore(s => s.panelWidth);
  return (
    <aside data-quick-note-rail aria-label={t("tutor.drawerTitle")} aria-busy="true"
      style={{ width: Math.min(width, maxWidth) }}
      className="ks-glass-sidebar-right flex shrink-0 items-center justify-center border-l">
      <Loader2 className="size-5 animate-spin text-muted-foreground" />
    </aside>
  );
}

function loadSidebarCollapsed(): boolean {
  try {
    return (
      typeof window === "undefined" ||
      window.localStorage?.getItem(SIDEBAR_COLLAPSED_KEY) !== "false"
    );
  } catch {
    return true;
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
    pathname.startsWith("/notes") ||
    pathname.startsWith("/review-studio") ||
    pathname.startsWith("/plans") ||
    pathname.startsWith("/reader") ||
    pathname.startsWith("/artifacts")
  );
}

const LEARNING_SUBLINKS = [
  { to: "/courses", key: "courses", icon: BookOpen },
  { to: "/files", key: "files", icon: FileText },
  { to: "/notes", key: "notes", icon: NotebookPen },
  { to: "/review-studio", key: "reviewStudio", icon: BookOpenCheck },
  { to: "/plans", key: "plans", icon: CalendarCheck },
] as const;

type TopSpaceId = "home" | "learning" | "assistant" | "extensions";

const PRIMARY_SPACES: ReadonlyArray<{
  key: TopSpaceId;
  to: string;
  labelKey: `nav.spaces.${"home" | "learningHub" | "aiAssistant" | "extensions"}`;
  ariaLabelKey?: "nav.skills";
  icon: typeof Home;
  end?: boolean;
}> = [
  { key: "home", to: "/", labelKey: "nav.spaces.home", icon: Home, end: true },
  { key: "learning", to: "/courses", labelKey: "nav.spaces.learningHub", icon: Layers },
  {
    key: "assistant",
    to: "/playground",
    labelKey: "nav.spaces.aiAssistant",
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
  const mainRef = useRef<HTMLElement>(null);
  // The shell stays mounted across routes. Leave in-page filters and reader jumps alone.
  useLayoutEffect(() => {
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, [location.pathname]);
  const { settings, update, resolvedTheme } = useSettings();
  const { appearance, updateAppearance } = useAppearance();
  const uiStyle = useUiStyleStore();
  const pomodoroCountdown = usePomodoroCountdown();
  const isReader = Boolean(useMatch("/reader/*"));
  const isAssistant = location.pathname === "/playground";
  const fullWidth = isReader || isAssistant;
  useEffect(() => {
    if (isAssistant) useTutorDrawerStore.getState().closeTutor();
  }, [isAssistant]);
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const taskDrawerOpen = useTaskDrawerStore((s) => s.isOpen);
  const tutorDrawerOpen = useTutorDrawerStore((s) => s.isOpen);
  // After the first open, hiding the drawer must not cancel a running reply.
  const [tutorStarted, setTutorStarted] = useState(false);
  useEffect(() => {
    if (tutorDrawerOpen) setTutorStarted(true);
  }, [tutorDrawerOpen]);
  const toggleTutor = useTutorDrawerStore((s) => s.toggleTutor);
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(loadSidebarCollapsed);
  const width = useSyncExternalStore(subscribeToResize, viewportWidth);
  // A temporary icon rail leaves the saved navigation preference intact.
  const compactDock = tutorDrawerOpen && width < 1280;
  const [expandInDock, setExpandInDock] = useState(false);
  // Only pinning changes the space reserved for navigation and the tutor.
  const rail = compactDock ? !expandInDock : sidebarCollapsed;
  const [hovered, setHovered] = useState(false);
  const [keyboardWithin, setKeyboardWithin] = useState(false);
  const hoverTimer = useRef<number | undefined>(undefined);
  const sidebarToggle = useRef<HTMLButtonElement>(null);
  const collapsed = rail && !hovered && !keyboardWithin;
  const sidebarAction = !rail ? t("sidebar.collapse") : collapsed ? t("sidebar.expand") : t("sidebar.pin");
  const shellWidth = (rail ? 64 : 224) + (uiStyle.chromeLayout === "floating" ? 40 : 0);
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
    refetchInterval: 6 * 60 * 60 * 1000,
    refetchIntervalInBackground: false,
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

  useEffect(() => () => window.clearTimeout(hoverTimer.current), []);

  const endHover = () => {
    window.clearTimeout(hoverTimer.current);
    setHovered(false);
  };

  const toggleCollapsed = () => {
    endHover();
    setKeyboardWithin(false);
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
    if (p.startsWith("/notes")) {
      return { label: t("nav.spaces.learningHub"), subLabel: t("nav.notes"), icon: NotebookPen };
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
    if (p.startsWith("/skills")) {
      return { label: t("nav.spaces.extensions"), subLabel: null, icon: Puzzle };
    }
    if (p.startsWith("/playground")) {
      return { label: t("nav.spaces.aiAssistant"), subLabel: null, icon: Sparkles };
    }
    if (p === "/profile") {
      return { label: t("profile.center"), subLabel: t("profile.title"), icon: UserRound };
    }
    if (p.startsWith("/settings")) {
      return { label: t("nav.settings"), subLabel: null, icon: Settings };
    }
    return { label: t("nav.spaces.home"), subLabel: null, icon: Home };
  })();
  const ActiveSectionIcon = activeNav.icon;

  const sidebarMotion = "duration-150 ease-out motion-reduce:transition-none";
  const sidebarFocus = "focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring";
  const navItem = ({ isActive }: { isActive: boolean }) =>
    cn(
      "flex h-10 shrink-0 items-center gap-3 rounded-xl px-3.5 text-sm whitespace-nowrap transition-colors",
      sidebarFocus,
      isActive
        ? "bg-foreground/9 font-medium text-foreground"
        : "text-foreground/80 hover:bg-foreground/6 hover:text-foreground",
    );

  return (
    <div
      className={cn(
        "relative flex h-full w-full overflow-hidden",
        isFloatingChrome && "gap-2.5 p-2.5",
      )}
    >
      <AppearanceProvider />
      <div className={cn("relative z-20 shrink-0 transition-[width]", sidebarMotion, rail ? "w-16" : "w-56")}>
        <aside
          data-testid="app-sidebar"
          data-collapsed={collapsed}
          data-chrome-layout={uiStyle.chromeLayout}
          onPointerEnter={(event) => {
            if (!rail || event.pointerType === "touch") return;
            window.clearTimeout(hoverTimer.current);
            // Keep the pressed item mounted when mouse focus replaces keyboard focus.
            if (keyboardWithin) {
              setHovered(true);
              return;
            }
            hoverTimer.current = window.setTimeout(() => setHovered(true), 140);
          }}
          onPointerLeave={endHover}
          onPointerCancel={endHover}
          onFocus={(event) => {
            setKeyboardWithin(event.target.matches(":focus-visible"));
          }}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget)) setKeyboardWithin(false);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape" && rail && !collapsed) {
              event.preventDefault();
              sidebarToggle.current?.focus();
              endHover();
              setKeyboardWithin(false);
            }
          }}
          className={cn(
            "absolute inset-y-0 left-0 flex flex-col overflow-clip p-2 transition-[width,background-color,box-shadow]",
            sidebarMotion,
            isFloatingChrome ? "ks-glass-chrome rounded-2xl border" : "ks-glass-sidebar border-r",
            rail && !collapsed && "ks-sidebar-preview",
            collapsed ? "w-16" : "w-56",
          )}
        >
          <div className="mb-3 flex h-11 shrink-0 items-center gap-1">
            <Button
              ref={sidebarToggle}
              type="button"
              variant="ghost"
              size="icon"
              data-testid="sidebar-collapse-toggle"
              aria-label={sidebarAction}
              aria-expanded={!collapsed}
              aria-pressed={!rail}
              title={sidebarAction}
              onClick={toggleCollapsed}
              className="mx-1 size-10 shrink-0 rounded-xl text-foreground/80 hover:bg-foreground/6"
            >
              {!rail ? <PanelLeftClose /> : collapsed ? <Menu className="size-5" /> : <Pin />}
            </Button>
            {!collapsed && <BrandLogo size="sm" showWordmark className="shrink-0" />}
          </div>

          {/* Clip the scroll area at its target width so the quota text doesn't rewrap mid-transition.
              The expanded rail has 13rem inside its padding, minus up to two borders. */}
          <div
            className={cn(
              "flex min-h-0 flex-1 flex-col overflow-x-hidden overflow-y-auto",
              collapsed ? "max-w-12" : "min-w-[calc(13rem-2px)]",
            )}
          >
            <nav
              data-testid="sidebar-primary-nav"
              className="flex shrink-0 flex-col gap-1 pb-2"
            >
              {PRIMARY_SPACES.map((space) => {
                const Icon = space.icon;
                const learning = space.key === "learning";
                return (
                  <NavLink
                    key={space.key}
                    to={space.to}
                    end={Boolean(space.end)}
                    data-testid={`nav-space-${space.key}`}
                    data-active={learning ? inLearningHub : undefined}
                    aria-label={space.ariaLabelKey ? t(space.ariaLabelKey) : undefined}
                    onMouseEnter={() => {
                      void preloadRouteForPathname(space.to).catch(() => {});
                    }}
                    onFocus={() => {
                      void preloadRouteForPathname(space.to).catch(() => {});
                    }}
                    className={learning ? navItem({ isActive: inLearningHub }) : navItem}
                  >
                    <Icon className="size-[18px] shrink-0" />
                    <span className={collapsed ? "sr-only" : "truncate"}>{t(space.labelKey)}</span>
                  </NavLink>
                );
              })}

              {!collapsed && (
                <div data-testid="nav-group-learning" className="mt-2 border-t border-foreground/10 pt-1">
                  <button
                    type="button"
                    data-testid="nav-learning-subnav-toggle"
                    aria-expanded={learningSubnavOpen}
                    aria-label={t("nav.spaces.toggleLearningSubnav")}
                    onClick={toggleLearningSubnav}
                    className={cn(
                      "flex w-full items-center justify-between rounded-lg px-3.5 py-2 text-xs font-medium whitespace-nowrap text-muted-foreground hover:text-foreground",
                      sidebarFocus,
                    )}
                  >
                    {t("sidebar.shortcuts")}
                    {learningSubnavOpen ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                  </button>
                  {learningSubnavOpen && (
                    <div data-testid="nav-learning-sublinks" className="flex flex-col">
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
                            className={cn(navItem({ isActive: isSubActive }), "h-9 text-[13px] [@media(max-height:700px)]:h-8")}
                          >
                            <SubIcon className="size-4 shrink-0" />
                            <span className="truncate">{t(`nav.${key}`)}</span>
                          </NavLink>
                        );
                      })}
                    </div>
                  )}
                </div>
              )}
            </nav>

            <ModelQuotaCard compact={collapsed} mainProviderId={settings?.roles?.main?.providerId} />
          </div>

          <div className="shrink-0 border-t border-foreground/10 pt-1">
            <button
              type="button"
              data-testid="sidebar-tasks-trigger"
              onClick={() => openDrawer()}
              className={cn(navItem({ isActive: taskDrawerOpen }), "relative w-full")}
            >
              <ListChecks className="size-[18px] shrink-0" />
              <span className={collapsed ? "sr-only" : "truncate"}>{t("tasks.sidebarButton")}</span>
              {activeTaskCount > 0 && (
                <span
                  data-testid="sidebar-tasks-badge"
                  className={cn(
                    "inline-flex min-w-5 items-center justify-center rounded-full bg-primary px-1.5 py-0.5 text-[11px] font-medium text-primary-foreground",
                    collapsed && "absolute top-0 right-0 min-w-4 px-1 py-0 text-[10px]",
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

          <div data-testid="sidebar-footer" className="flex shrink-0 flex-col">
            <NavLink
              to="/settings"
              onMouseEnter={() => {
                void preloadRouteForPathname("/settings").catch(() => {});
              }}
              onFocus={() => {
                void preloadRouteForPathname("/settings").catch(() => {});
              }}
              className={navItem}
            >
              <Settings className="size-[18px] shrink-0" />
              <span className={collapsed ? "sr-only" : "truncate"}>{t("nav.settings")}</span>
            </NavLink>
            <button
              type="button"
              className={navItem({ isActive: false })}
              title={t("common.switchLanguage")}
              disabled={!settings}
              onClick={() => update({ uiLang: settings?.uiLang === "zh-CN" ? "en-US" : "zh-CN" })}
            >
              <Languages className="size-[18px] shrink-0" />
              <span className={collapsed ? "sr-only" : "truncate"}>{t("common.switchLanguage")}</span>
            </button>
            <button
              type="button"
              className={navItem({ isActive: false })}
              title={t("common.toggleTheme")}
              disabled={!settings}
              onClick={handleToggleTheme}
            >
              {resolvedTheme === "dark" ? <Sun className="size-[18px] shrink-0" /> : <Moon className="size-[18px] shrink-0" />}
              <span className={collapsed ? "sr-only" : "truncate"}>{t("common.toggleTheme")}</span>
            </button>
            <NavLink
              to="/profile"
              aria-label={t("profile.title")}
              title={t("profile.title")}
              onMouseEnter={() => void preloadRouteForPathname("/profile").catch(() => {})}
              onFocus={() => void preloadRouteForPathname("/profile").catch(() => {})}
              className={navItem}
            >
              <SidebarAvatar />
              <span className={collapsed ? "sr-only" : "truncate"}>{t("profile.mine")}</span>
            </NavLink>
          </div>
        </aside>
      </div>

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
            <span className="inline-flex min-w-0 items-center gap-1.5 py-1 font-medium text-foreground">
              <ActiveSectionIcon className="size-3.5 shrink-0 text-muted-foreground" />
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
              className="inline-flex h-8 items-center gap-2 rounded-lg px-3 text-xs font-medium text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground"
            >
              <Search className="size-3.5" />
              <span className="hidden @min-[860px]/workspace:inline">{t("spotlight.triggerLabel")}</span>
              <kbd className="hidden rounded border border-foreground/10 @min-[680px]/workspace:inline px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                Ctrl+K
              </kbd>
            </button>

            <StudyStatus />
            {pomodoroCountdown.isRunning && (
              <button
                type="button"
                data-testid="topbar-pomodoro-pill"
                title={t("home.bento.pomodoroShowMini")}
                onClick={() => void showPomodoroWindow()}
                className="inline-flex h-8 items-center gap-1.5 rounded-full border border-amber-500/35 bg-amber-500/10 px-2.5 text-xs font-semibold text-amber-700 transition-colors hover:bg-amber-500/20 dark:text-amber-300"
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
                className="inline-flex h-8 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium text-primary-text transition-colors hover:bg-foreground/6"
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
                "inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium transition-colors",
                zenPeek
                  ? "bg-foreground/7 text-foreground"
                  : "text-muted-foreground hover:bg-foreground/5 hover:text-foreground",
              )}
            >
              <Eye className="size-3.5" />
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
                "inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium transition-colors",
                tutorDrawerOpen
                  ? "bg-foreground/7 text-foreground"
                  : "text-muted-foreground hover:bg-foreground/5 hover:text-foreground",
              )}
            >
              {tutorDrawerOpen ? (
                <PanelRightClose className="size-3.5" />
              ) : (
                <PanelRightOpen className="size-3.5" />
              )}
              <span className="hidden @min-[760px]/workspace:inline">{t("tutor.drawerTitle")}</span>
            </button>

            <QuickAppearancePopover />
          </div>
        </header>

        <main
          ref={mainRef}
          data-testid="app-main"
          data-quick-note-workspace
          className={cn(
            "relative min-w-0 flex-1 transition-opacity duration-300",
            fullWidth ? "overflow-hidden" : "ks-scroll-stable ks-scroll-stable-both overflow-y-auto",
            zenPeek && "pointer-events-none select-none opacity-0",
          )}
        >
          {fullWidth ? (
            <div className="h-full overflow-hidden">
              <Outlet />
            </div>
          ) : (
            <div
              className={cn(
                "mx-auto w-full min-w-0 px-4",
                location.pathname === "/" ? "py-3" : "max-w-6xl py-6",
                location.pathname === "/notes" && "h-full",
              )}
            >
              <Outlet />
            </div>
          )}
        </main>
      </div>

      {(tutorDrawerOpen || tutorStarted) && (
        <Suspense fallback={tutorDrawerOpen && <TutorLoading maxWidth={tutorMaxWidth} />}>
          <TutorDrawer maxWidth={tutorMaxWidth} />
        </Suspense>
      )}
      {!tutorDrawerOpen && isReader && <div data-quick-note-rail className="h-full shrink-0 empty:hidden" />}

      {zenPeek && (
        <div className="pointer-events-none fixed inset-x-0 bottom-6 z-40 flex justify-center px-4">
          <button
            type="button"
            data-testid="zen-peek-exit-pill"
            onClick={() => setZenPeek(false)}
            className="ks-glass-dense pointer-events-auto inline-flex items-center gap-2 rounded-full px-4 py-2 text-xs font-medium text-foreground transition-transform hover:scale-[1.02]"
          >
            <EyeOff className="size-3.5" />
            <span>{t("quickAppearance.zenPeekExit")}</span>
          </button>
        </div>
      )}

      <SpotlightCommandPalette
        isOpen={spotlightOpen}
        onOpenChange={setSpotlightOpen}
      />
      <TaskDrawer />
      <AgentReminders />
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
