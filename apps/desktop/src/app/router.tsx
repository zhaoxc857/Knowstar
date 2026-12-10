import { lazy, Suspense, type ComponentType } from "react";
import { createHashRouter, matchRoutes, type RouteObject } from "react-router";
import { AppShell } from "@/app/AppShell";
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

interface PreloadableLazyRoute {
  element: RouteObject["element"];
  preload: () => Promise<{ default: ComponentType }>;
}

function createLazyRoute<K extends string, T extends Record<K, ComponentType>>(
  importer: () => Promise<T>,
  exportName: K,
): PreloadableLazyRoute {
  let resolvedComponent: ComponentType | null = null;
  let pendingImport: Promise<{ default: ComponentType }> | null = null;

  const preload = () => {
    if (!pendingImport) {
      pendingImport = importer().then((mod) => {
        resolvedComponent = mod[exportName];
        return { default: resolvedComponent };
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
    children: [
      { index: true, element: <HomePage /> },
      { path: "courses", element: coursesRoute.element },
      { path: "courses/:courseId", element: courseDetailRoute.element },
      { path: "files", element: singleFileRoute.element },
      { path: "plans", element: plansRoute.element },
      { path: "plans/:planId", element: planDetailRoute.element },
      { path: "research", element: researchRoute.element },
      { path: "research/:projectId", element: researchProjectRoute.element },
      { path: "artifacts/:artifactId", element: artifactDetailRoute.element },
      { path: "reader/:materialId", element: materialReaderRoute.element },
      { path: "skills", element: skillsRoute.element },
      { path: "playground", element: playgroundRoute.element },
      { path: "settings", element: settingsRoute.element },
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
  void preloadRouteForPathname(pathname);
}

// Hash routing: the Tauri asset server has no SPA fallback for deep links.
export const router = createHashRouter(routes);

preloadForPathname(router.state.location.pathname);
router.subscribe((state) => {
  preloadForPathname(state.location.pathname);
});
