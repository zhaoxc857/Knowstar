import { StrictMode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { QuickNoteExitGuard } from "@/features/quickNotes/QuickNoteExitGuard";
import { createRoot } from "react-dom/client";
import "./index.css";
import { detectLang, initI18n } from "@/i18n";
import { initPomodoroAppearance, isPomodoroWindow } from "@/features/pomodoro/pomodoroWindow";

async function start() {
  const root = createRoot(document.getElementById("root")!);
  if (isPomodoroWindow()) {
    const [{ PomodoroMini }] = await Promise.all([
      import("@/features/pomodoro/PomodoroMini"),
      initPomodoroAppearance(),
    ]);
    root.render(<StrictMode><PomodoroMini /></StrictMode>);
    return;
  }

  const [{ router }, { QueryClient, QueryClientProvider }, { RouterProvider }, { PomodoroOverlay }] =
    await Promise.all([
      import("@/app/router"),
      import("@tanstack/react-query"),
      import("react-router"),
      import("@/features/pomodoro/PomodoroOverlay"),
      import("katex/dist/katex.min.css"),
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
        <PomodoroOverlay />
      </QueryClientProvider>
    </StrictMode>,
  );
}

void start();
