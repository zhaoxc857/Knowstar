import { StrictMode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { createRoot } from "react-dom/client";
import "./index.css";
import { detectLang, initI18n } from "@/i18n";
import { initPomodoroAppearance, isPomodoroWindow } from "@/features/pomodoro/pomodoroWindow";

async function start() {
  const root = createRoot(document.getElementById("root")!);
  if (isPomodoroWindow()) {
    const [{ PomodoroMini }, { StudyRecorder }] = await Promise.all([
      import("@/features/pomodoro/PomodoroMini"),
      import("@/features/studyCapture/StudyRecorder"),
      initPomodoroAppearance(),
    ]);
    root.render(<StrictMode><StudyRecorder /><PomodoroMini /></StrictMode>);
    return;
  }

  const [{ router }, { QueryClient, QueryClientProvider }, { RouterProvider }, { PomodoroOverlay }, { QuickNoteExitGuard }, { StudyRecorder }] =
    await Promise.all([
      import("@/app/router"),
      import("@tanstack/react-query"),
      import("react-router"),
      import("@/features/pomodoro/PomodoroOverlay"),
      import("@/features/quickNotes/QuickNoteExitGuard"),
      import("@/features/studyCapture/StudyRecorder"),
      initI18n(detectLang()),
    ]);
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
        refetchOnWindowFocus: false,
        staleTime: 15_000,
        gcTime: 300_000,
      },
    },
  });
  root.render(
    <StrictMode>
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
        {isTauri() && <QuickNoteExitGuard />}
        <StudyRecorder />
        <PomodoroOverlay />
      </QueryClientProvider>
    </StrictMode>,
  );
}

void start();
