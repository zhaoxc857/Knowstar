import { useRef, type KeyboardEvent } from "react";
import {
  BookOpen,
  BookOpenCheck,
  CalendarCheck,
  FileText,
  Layers,
} from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import { preloadRouteForPathname } from "@/app/router";
import { cn } from "@/lib/utils";

export type LearningSpaceTabId = "courses" | "files" | "reviewStudio" | "plans";

export interface LearningSpaceTabDef {
  id: LearningSpaceTabId;
  to: string;
  labelKey: `learningSpace.tabs.${LearningSpaceTabId}`;
  icon: typeof BookOpen;
}

export const LEARNING_SPACE_TABS: readonly LearningSpaceTabDef[] = [
  {
    id: "courses",
    to: "/courses",
    labelKey: "learningSpace.tabs.courses",
    icon: BookOpen,
  },
  {
    id: "files",
    to: "/files",
    labelKey: "learningSpace.tabs.files",
    icon: FileText,
  },
  {
    id: "reviewStudio",
    to: "/review-studio",
    labelKey: "learningSpace.tabs.reviewStudio",
    icon: BookOpenCheck,
  },
  {
    id: "plans",
    to: "/plans",
    labelKey: "learningSpace.tabs.plans",
    icon: CalendarCheck,
  },
] as const;

export function resolveLearningSpaceTab(pathname: string): LearningSpaceTabId {
  if (pathname.startsWith("/files") || pathname.startsWith("/reader") || pathname.startsWith("/artifacts")) {
    return "files";
  }
  if (pathname.startsWith("/review-studio")) {
    return "reviewStudio";
  }
  if (pathname.startsWith("/plans")) {
    return "plans";
  }
  return "courses";
}

export interface LearningSpaceTabsProps {
  activeTab?: LearningSpaceTabId;
  className?: string;
}

export function LearningSpaceTabs({ activeTab, className }: LearningSpaceTabsProps) {
  const { t } = useTranslation();
  const location = useLocation();
  const navigate = useNavigate();
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const resolvedActive = activeTab ?? resolveLearningSpaceTab(location.pathname);

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const count = LEARNING_SPACE_TABS.length;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") {
      nextIndex = (index + 1) % count;
    } else if (event.key === "ArrowLeft") {
      nextIndex = (index - 1 + count) % count;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = count - 1;
    }
    if (nextIndex !== null) {
      event.preventDefault();
      tabRefs.current[nextIndex]?.focus();
    }
  };

  return (
    <div
      data-testid="learning-space-tabs"
      className={cn(
        "flex flex-wrap items-center justify-between gap-2",
        className,
      )}
    >
      <div className="inline-flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
        <Layers className="size-3.5 text-primary" />
        <span>{t("learningSpace.label")}</span>
      </div>

      <div
        role="tablist"
        aria-label={t("learningSpace.navAriaLabel")}
        className="ks-glass-chrome inline-flex max-w-full items-center gap-1 overflow-x-auto rounded-2xl border p-1"
      >
        {LEARNING_SPACE_TABS.map((tab, index) => {
          const Icon = tab.icon;
          const isActive = resolvedActive === tab.id;
          return (
            <button
              key={tab.id}
              ref={(el) => {
                tabRefs.current[index] = el;
              }}
              type="button"
              role="tab"
              aria-selected={isActive}
              tabIndex={isActive ? 0 : -1}
              data-testid={`learning-space-tab-${tab.id}`}
              onMouseEnter={() => {
                void preloadRouteForPathname(tab.to).catch(() => {});
              }}
              onFocus={() => {
                void preloadRouteForPathname(tab.to).catch(() => {});
              }}
              onKeyDown={(e) => handleKeyDown(e, index)}
              onClick={() => {
                if (location.pathname !== tab.to || location.search) {
                  navigate(tab.to);
                }
              }}
              className={cn(
                "inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-xl px-3 py-1.5 text-xs font-medium transition-all",
                isActive
                  ? "ks-glass-pill border border-primary/30 bg-primary/12 text-foreground shadow-xs"
                  : "border border-transparent text-foreground/75 hover:bg-foreground/5 hover:text-foreground",
              )}
            >
              <Icon className={cn("size-3.5 shrink-0", isActive ? "text-primary" : "text-muted-foreground")} />
              <span>{t(tab.labelKey)}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
