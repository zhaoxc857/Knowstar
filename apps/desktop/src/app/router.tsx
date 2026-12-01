import { createHashRouter } from "react-router";
import { AppShell } from "@/app/AppShell";
import { HomePage } from "@/features/home/HomePage";
import { CoursesPage, PlansPage, SkillsPage } from "@/features/placeholders";
import { PlaygroundPage } from "@/features/playground/PlaygroundPage";
import { SettingsPage } from "@/features/settings/SettingsPage";

// Hash routing: the Tauri asset server has no SPA fallback for deep links.
export const router = createHashRouter([
  {
    path: "/",
    element: <AppShell />,
    children: [
      { index: true, element: <HomePage /> },
      { path: "courses", element: <CoursesPage /> },
      { path: "plans", element: <PlansPage /> },
      { path: "skills", element: <SkillsPage /> },
      { path: "playground", element: <PlaygroundPage /> },
      { path: "settings", element: <SettingsPage /> },
    ],
  },
]);
