import { createHashRouter } from "react-router";
import { AppShell } from "@/app/AppShell";
import { ArtifactDetailPage } from "@/features/artifacts/ArtifactDetailPage";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import { CoursesPage } from "@/features/courses/CoursesPage";
import { HomePage } from "@/features/home/HomePage";
import { SkillsPage } from "@/features/skills/SkillsPage";
import { PlanDetailPage } from "@/features/plans/PlanDetailPage";
import { PlansPage } from "@/features/plans/PlansPage";
import { PlaygroundPage } from "@/features/playground/PlaygroundPage";
import { MaterialReaderPage } from "@/features/reader/MaterialReaderPage";
import { ResearchPage } from "@/features/research/ResearchPage";
import { ResearchProjectPage } from "@/features/research/ResearchProjectPage";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { SingleFilePage } from "@/features/singlefile/SingleFilePage";

// Hash routing: the Tauri asset server has no SPA fallback for deep links.
export const router = createHashRouter([
  {
    path: "/",
    element: <AppShell />,
    children: [
      { index: true, element: <HomePage /> },
      { path: "courses", element: <CoursesPage /> },
      { path: "courses/:courseId", element: <CourseDetailPage /> },
      { path: "files", element: <SingleFilePage /> },
      { path: "plans", element: <PlansPage /> },
      { path: "plans/:planId", element: <PlanDetailPage /> },
      { path: "research", element: <ResearchPage /> },
      { path: "research/:projectId", element: <ResearchProjectPage /> },
      { path: "artifacts/:artifactId", element: <ArtifactDetailPage /> },
      { path: "reader/:materialId", element: <MaterialReaderPage /> },
      { path: "skills", element: <SkillsPage /> },
      { path: "playground", element: <PlaygroundPage /> },
      { path: "settings", element: <SettingsPage /> },
    ],
  },
]);
