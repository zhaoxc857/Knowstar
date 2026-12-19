import { lazy, Suspense, type ComponentType } from "react";
import { AlertTriangle, Compass, Home, RefreshCw } from "lucide-react";
import {
  createHashRouter,
  isRouteErrorResponse,
  Link,
  matchRoutes,
  useRouteError,
  type RouteObject,
} from "react-router";
import { useTranslation } from "react-i18next";
import { AppShell } from "@/app/AppShell";
import { Button, buttonVariants } from "@/components/ui/button";
import { HomePage } from "@/features/home/HomePage";

function RouteGlassSkeleton() {
  return (
    <div
      data-testid="route-glass-skeleton"
      aria-busy="true"
      className="space-y-4 py-2"
    >
      <div className="ks-glass-chrome h-20 animate-pulse rounded-2xl border" />
      <div className="grid gap-4 md:grid-cols-2">
        <div className="ks-glass-surface h-44 animate-pulse rounded-2xl border" />
        <div className="ks-glass-surface h-44 animate-pulse rounded-2xl border" />
      </div>
    </div>
  );
}

export function RouteErrorBoundary() {
  const { t } = useTranslation();
  const error = useRouteError();

  let detail = "";
  if (isRouteErrorResponse(error)) {
    detail = `${error.status} ${error.statusText}`.trim();
  } else if (error instanceof Error) {
    detail = error.message;
  } else if (error !== undefined && error !== null) {
    detail = String(error);
  }

  return (
    <div
      role="alert"
      data-testid="route-error-boundary"
      className="flex h-full min-h-full items-center justify-center overflow-y-auto p-6"
    >
      <div className="ks-glass-dense w-full max-w-lg space-y-4 rounded-2xl border p-6 text-center">
        <div className="mx-auto flex size-11 items-center justify-center rounded-full bg-destructive/12 text-destructive">
          <AlertTriangle className="size-5" />
        </div>
        <div className="space-y-1.5">
          <h1 className="text-base font-semibold text-foreground">
            {t("common.routeErrorTitle")}
          </h1>
          <p className="text-xs leading-relaxed text-muted-foreground">
            {t("common.routeErrorDesc")}
          </p>
        </div>
        {detail && (
          <code className="ks-glass-surface block max-h-28 overflow-auto break-all rounded-lg border px-3 py-2 text-left text-[11px] text-muted-foreground">
            {detail}
          </code>
        )}
        <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
          <Link
            to="/"
            data-testid="route-error-home-btn"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <Home className="size-3.5" />
            {t("common.backToHome")}
          </Link>
          <Button
            type="button"
            size="sm"
            data-testid="route-error-reload-btn"
            onClick={() => {
              if (typeof window !== "undefined") {
                window.location.reload();
              }
            }}
          >
            <RefreshCw className="size-3.5" />
            {t("common.reloadApp")}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function RouteNotFoundPage() {
  const { t } = useTranslation();
  return (
    <div
      data-testid="route-not-found"
      className="flex min-h-[50vh] items-center justify-center p-6"
    >
      <div className="ks-glass-surface w-full max-w-md space-y-4 rounded-2xl border p-6 text-center">
        <div className="mx-auto flex size-11 items-center justify-center rounded-full bg-primary/12 text-primary">
          <Compass className="size-5" />
        </div>
        <div className="space-y-1.5">
          <h1 className="text-base font-semibold text-foreground">
            {t("common.notFoundTitle")}
          </h1>
          <p className="text-xs leading-relaxed text-muted-foreground">
            {t("common.notFoundDesc")}
          </p>
        </div>
        <div className="pt-1">
          <Link
            to="/"
            data-testid="route-not-found-home-btn"
            className={buttonVariants({ variant: "default", size: "sm" })}
          >
            <Home className="size-3.5" />
            {t("common.backToHome")}
          </Link>
        </div>
      </div>
    </div>
  );
}

interface PreloadableLazyRoute {
  element: RouteObject["element"];
  preload: () => Promise<{ default: ComponentType }>;
}

export function createLazyRoute<K extends string, T extends Record<K, ComponentType>>(
  importer: () => Promise<T>,
  exportName: K,
): PreloadableLazyRoute {
  let resolvedComponent: ComponentType | null = null;
  let pendingImport: Promise<{ default: ComponentType }> | null = null;

  const preload = () => {
    if (!pendingImport) {
      pendingImport = importer()
        .then((mod) => {
          resolvedComponent = mod[exportName];
          return { default: resolvedComponent };
        })
        .catch((err) => {
          pendingImport = null;
          resolvedComponent = null;
          throw err;
        });
    }
    return pendingImport;
  };

  const LazyPage = lazy(preload);

  function LazyRouteElement() {
    const Resolved = resolvedComponent;
    if (Resolved) {
      return <Resolved />;
    }
    return (
      <Suspense fallback={<RouteGlassSkeleton />}>
        <LazyPage />
      </Suspense>
    );
  }

  return {
    element: <LazyRouteElement />,
    preload,
  };
}

const coursesRoute = createLazyRoute(
  () => import("@/features/courses/CoursesPage"),
  "CoursesPage",
);
const courseDetailRoute = createLazyRoute(
  () => import("@/features/courses/CourseDetailPage"),
  "CourseDetailPage",
);
const singleFileRoute = createLazyRoute(
  () => import("@/features/singlefile/SingleFilePage"),
  "SingleFilePage",
);
const reviewStudioRoute = createLazyRoute(
  () => import("@/features/review/ReviewStudioPage"),
  "ReviewStudioPage",
);
const plansRoute = createLazyRoute(
  () => import("@/features/plans/PlansPage"),
  "PlansPage",
);
const planDetailRoute = createLazyRoute(
  () => import("@/features/plans/PlanDetailPage"),
  "PlanDetailPage",
);
const researchRoute = createLazyRoute(
  () => import("@/features/research/ResearchPage"),
  "ResearchPage",
);
const researchProjectRoute = createLazyRoute(
  () => import("@/features/research/ResearchProjectPage"),
  "ResearchProjectPage",
);
const artifactDetailRoute = createLazyRoute(
  () => import("@/features/artifacts/ArtifactDetailPage"),
  "ArtifactDetailPage",
);
const materialReaderRoute = createLazyRoute(
  () => import("@/features/reader/MaterialReaderPage"),
  "MaterialReaderPage",
);
const skillsRoute = createLazyRoute(
  () => import("@/features/skills/SkillsPage"),
  "SkillsPage",
);
const playgroundRoute = createLazyRoute(
  () => import("@/features/playground/PlaygroundPage"),
  "PlaygroundPage",
);
const settingsRoute = createLazyRoute(
  () => import("@/features/settings/SettingsPage"),
  "SettingsPage",
);

const PRELOAD_BY_PATH: Record<string, () => Promise<unknown>> = {
  courses: coursesRoute.preload,
  "courses/:courseId": courseDetailRoute.preload,
  files: singleFileRoute.preload,
  "review-studio": reviewStudioRoute.preload,
  plans: plansRoute.preload,
  "plans/:planId": planDetailRoute.preload,
  research: researchRoute.preload,
  "research/:projectId": researchProjectRoute.preload,
  "artifacts/:artifactId": artifactDetailRoute.preload,
  "reader/:materialId": materialReaderRoute.preload,
  skills: skillsRoute.preload,
  playground: playgroundRoute.preload,
  settings: settingsRoute.preload,
};

const routes: RouteObject[] = [
  {
    path: "/",
    element: <AppShell />,
    errorElement: <RouteErrorBoundary />,
    children: [
      { index: true, element: <HomePage /> },
      { path: "courses", element: coursesRoute.element },
      { path: "courses/:courseId", element: courseDetailRoute.element },
      { path: "files", element: singleFileRoute.element },
      { path: "review-studio", element: reviewStudioRoute.element },
      { path: "plans", element: plansRoute.element },
      { path: "plans/:planId", element: planDetailRoute.element },
      { path: "research", element: researchRoute.element },
      { path: "research/:projectId", element: researchProjectRoute.element },
      { path: "artifacts/:artifactId", element: artifactDetailRoute.element },
      { path: "reader/:materialId", element: materialReaderRoute.element },
      { path: "skills", element: skillsRoute.element },
      { path: "playground", element: playgroundRoute.element },
      { path: "settings", element: settingsRoute.element },
      { path: "*", element: <RouteNotFoundPage /> },
    ],
  },
];

export async function preloadRouteForPathname(pathname: string): Promise<void> {
  const cleanPath = pathname.split("?")[0].split("#")[0] || "/";
  const matched = matchRoutes(routes, cleanPath);
  if (!matched) return;
  const tasks: Array<Promise<unknown>> = [];
  for (const m of matched) {
    if (m.route.path && PRELOAD_BY_PATH[m.route.path]) {
      tasks.push(PRELOAD_BY_PATH[m.route.path]());
    }
  }
  if (tasks.length > 0) {
    await Promise.all(tasks);
  }
}

function preloadForPathname(pathname: string) {
  void preloadRouteForPathname(pathname).catch(() => {});
}

// Hash routing: the Tauri asset server has no SPA fallback for deep links.
export const router = createHashRouter(routes);

preloadForPathname(router.state.location.pathname);
router.subscribe((state) => {
  preloadForPathname(state.location.pathname);
});
