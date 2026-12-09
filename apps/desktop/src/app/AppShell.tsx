import { useEffect, useState } from "react";
import {
  BookOpen,
  CalendarCheck,
  FileText,
  FlaskConical,
  GraduationCap,
  Home,
  Languages,
  ListChecks,
  Moon,
  Puzzle,
  Settings,
  Sun,
} from "lucide-react";
import { NavLink, Outlet, useMatch } from "react-router";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { useSettings } from "@/app/useSettings";
import { ModelQuotaCard } from "@/components/ModelQuotaCard";
import { TaskDrawer } from "@/components/TaskDrawer";
import { OnboardingModal, OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
import { TutorDrawer } from "@/features/tutor/TutorDrawer";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

const NAV = [
  { to: "/", key: "home", icon: Home, end: true },
  { to: "/courses", key: "courses", icon: BookOpen },
  { to: "/files", key: "files", icon: FileText },
  { to: "/plans", key: "plans", icon: CalendarCheck },
  { to: "/research", key: "research", icon: GraduationCap },
  { to: "/skills", key: "skills", icon: Puzzle },
  { to: "/playground", key: "playground", icon: FlaskConical },
] as const;

export function AppShell() {
  const { t } = useTranslation();
  const { settings, update, resolvedTheme } = useSettings();
  const isReader = Boolean(useMatch("/reader/*"));
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const [manualOnboardingOpen, setManualOnboardingOpen] = useState(false);
  const [autoOnboardingActive, setAutoOnboardingActive] = useState(false);
  const [dismissedAutoOnboarding, setDismissedAutoOnboarding] = useState(false);

  const providersQuery = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
  });

  useEffect(() => {
    const onOpenOnboarding = () => setManualOnboardingOpen(true);
    window.addEventListener(OPEN_ONBOARDING_EVENT, onOpenOnboarding);
    return () => window.removeEventListener(OPEN_ONBOARDING_EVENT, onOpenOnboarding);
  }, []);

  const shouldAutoOpenOnboarding =
    settings?.onboardingCompleted === false &&
    providersQuery.isSuccess &&
    !providersQuery.data.some((p) => p.hasKey);

  useEffect(() => {
    if (shouldAutoOpenOnboarding && !dismissedAutoOnboarding) {
      setAutoOnboardingActive(true);
    }
  }, [dismissedAutoOnboarding, shouldAutoOpenOnboarding]);

  const onboardingOpen = manualOnboardingOpen || autoOnboardingActive;

  const tasksQuery = useQuery({
    queryKey: ["tasks"],
    queryFn: async () => (await api.taskList()) ?? [],
  });
  const activeTaskCount = (tasksQuery.data ?? []).filter(
    (task) =>
      task.status === "running" ||
      task.status === "paused" ||
      task.status === "queued" ||
      task.status === "awaiting_approval",
  ).length;

  const navItem = ({ isActive }: { isActive: boolean }) =>
    cn(
      "flex items-center gap-3 rounded-md px-3 py-2 text-sm transition-colors",
      isActive ? "bg-accent font-medium text-accent-foreground" : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
    );

  return (
    <div className="flex h-full">
      <aside className="flex w-56 shrink-0 flex-col border-r border-border bg-sidebar p-3">
        <div className="mb-6 flex items-center gap-2 px-2 pt-2">
          <img src="/logo.svg" alt="" className="size-8" />
          <div>
            <div className="font-semibold">{t("app.name")}</div>
            <div className="text-xs text-muted-foreground">{t("app.tagline")}</div>
          </div>
        </div>
        <nav className="flex flex-1 flex-col gap-1">
          {NAV.map(({ to, key, icon: Icon, ...rest }) => (
            <NavLink key={key} to={to} end={"end" in rest} className={navItem}>
              <Icon className="size-4" />
              {t(`nav.${key}`)}
            </NavLink>
          ))}
        </nav>
        <div className="mb-2">
          <button
            type="button"
            data-testid="sidebar-tasks-trigger"
            onClick={() => openDrawer()}
            className="flex w-full items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-sm text-foreground transition-colors hover:bg-accent"
          >
            <span className="flex items-center gap-2.5">
              <ListChecks className="size-4 text-primary" />
              <span>{t("tasks.sidebarButton")}</span>
            </span>
            {activeTaskCount > 0 && (
              <span
                data-testid="sidebar-tasks-badge"
                className="inline-flex min-w-5 items-center justify-center rounded-full bg-primary px-1.5 py-0.5 text-[11px] font-medium text-primary-foreground"
              >
                {activeTaskCount}
              </span>
            )}
          </button>
        </div>
        <ModelQuotaCard />
        <div className="flex items-center gap-1 border-t border-border pt-3">
          <NavLink to="/settings" className={(s) => cn(navItem(s), "flex-1")}>
            <Settings className="size-4" />
            {t("nav.settings")}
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
            onClick={() => update({ theme: resolvedTheme === "dark" ? "light" : "dark" })}
          >
            {resolvedTheme === "dark" ? <Sun /> : <Moon />}
          </Button>
        </div>
      </aside>
      <main className={cn("flex-1", isReader ? "overflow-hidden" : "overflow-y-auto")}>
        {isReader ? (
          <div className="h-full overflow-hidden">
            <Outlet />
          </div>
        ) : (
          <div className="mx-auto max-w-5xl p-8">
            <Outlet />
          </div>
        )}
      </main>
      <TaskDrawer />
      <TutorDrawer />
      <OnboardingModal
        isOpen={onboardingOpen}
        onClose={() => {
          setManualOnboardingOpen(false);
          setAutoOnboardingActive(false);
          setDismissedAutoOnboarding(true);
        }}
      />
    </div>
  );
}
