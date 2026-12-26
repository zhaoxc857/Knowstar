import { StrictMode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { firstUnsavedMaterial, flushNotes } from "@/features/quickNotes/noteSession";
import { createRoot } from "react-dom/client";
import "./index.css";
import i18n, { detectLang, initI18n } from "@/i18n";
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
  if (isTauri()) {
    await getCurrentWindow().onCloseRequested(async event => {
      if (await flushNotes()) return;
      event.preventDefault();
      const id = firstUnsavedMaterial();
      if (id && window.confirm(i18n.t("quickNotes.exitWarning"))) {
        window.location.hash = "/notes?material=" + encodeURIComponent(id);
      }
    }).catch(error => console.error("Could not register the quick note close handler", error));
  }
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
        <PomodoroOverlay />
      </QueryClientProvider>
    </StrictMode>,
  );
}

void start();
