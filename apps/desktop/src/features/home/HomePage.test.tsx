import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { buildPracticeTabSearchParams } from "@/components/learning/LearningWorkspaceTabs";
import { QUICK_CLIP_PREFILL_EVENT } from "@/components/QuickClipModal";
import { POMODORO_STORAGE_KEY, UI_STYLE_STORAGE_KEY } from "@/stores/uiStyleStore";
import { HomePage, formatLocalDateYmd } from "@/features/home/HomePage";
import { OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
import { formatLocalDateYmd as formatPlanLocalDateYmd } from "@/features/plans/PlanSchedulePanel";
import type {
  ArtifactSummary,
  Course,
  Material,
  PlanDailyTaskView,
  StudyPlan,
} from "@/lib/ipc";
import { buildPlanTaskDeepLink, stageToTab } from "@/lib/learningNavigation";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";

function RouteProbe({ testId }: { testId: string }) {
  const loc = useLocation();
  return <div data-testid={testId}>{`${loc.pathname}${loc.search}`}</div>;
}

describe("HomePage Study Plans & Today's Tasks view", () => {
  afterEach(() => {
    clearMocks();
    vi.useRealTimers();
    vi.restoreAllMocks();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    window.localStorage.removeItem(POMODORO_STORAGE_KEY);
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
  });

  it("renders today's tasks checklist and toggles task completion", async () => {
    let tasks: PlanDailyTaskView[] = [
      {
        id: "dt1",
        planId: "p1",
        planTitle: "Finals Prep",
        courseId: "c1",
        kpId: "kp1",
        kpTitle: "Limits",
        stage: "practice",
        title: "Practice: Limits",
        scheduledDate: "2026-12-02",
        ord: 0,
        completed: false,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "material_list") return [];
      if (cmd === "home_today_tasks") return tasks;
      if (cmd === "plan_daily_task_update_status") {
        const { taskId, completed } = args as { taskId: string; completed: boolean };
        tasks = tasks.map((t) => (t.id === taskId ? { ...t, completed } : t));
        return tasks.find((t) => t.id === taskId);
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    const row = await screen.findByTestId("today-task-dt1");
    const checkbox = row.querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(checkbox);
    await waitFor(() => {
      expect((screen.getByTestId("today-task-dt1").querySelector('input[type="checkbox"]') as HTMLInputElement).checked).toBe(true);
    });
  });

  it("displays an accessible alert when toggling today's task fails", async () => {
    const task: PlanDailyTaskView = {
      id: "dt_err",
      planId: "p1",
      planTitle: "Finals Prep",
      courseId: "c1",
      kpId: "kp1",
      kpTitle: "Limits",
      stage: "practice",
      title: "Practice: Limits",
      scheduledDate: "2026-12-02",
      ord: 0,
      completed: false,
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "material_list") return [];
      if (cmd === "home_today_tasks") return [task];
      if (cmd === "plan_daily_task_update_status") {
        throw { code: "db", message: "task update failed" };
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    const row = await screen.findByTestId("today-task-dt_err");
    fireEvent.click(row.querySelector('input[type="checkbox"]')!);
    expect(await screen.findByRole("alert")).toHaveTextContent("task update failed");
  });

  it("renders only Study Plans and Today's Tasks without extra clutter cards", async () => {
    const plan: StudyPlan = {
      id: "plan-finals",
      title: "Calculus & Linear Algebra Finals",
      goal: "Master eigenvalues and series convergence",
      deadline: Date.parse("2026-12-25T00:00:00Z"),
      courseId: null,
      materialIds: ["m1", "m2"],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "plan_list") return [plan];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />);
    expect(await screen.findByTestId("home-today-tasks-card")).toBeInTheDocument();
    expect(await screen.findByTestId("home-study-plans-card")).toBeInTheDocument();
    expect(await screen.findByTestId("home-plan-card-plan-finals")).toHaveTextContent(
      "Calculus & Linear Algebra Finals",
    );

    const pulse = screen.getByTestId("bento-widget-todayPulse");
    expect(pulse).toHaveTextContent("今天还没有安排任务");
    expect(pulse).not.toHaveTextContent("0%");
    expect(screen.queryByTestId("bento-today-pulse-ring")).not.toBeInTheDocument();
    expect(screen.queryByTestId("home-context-today")).not.toBeInTheDocument();
    expect(screen.queryByTestId("home-context-courses")).not.toBeInTheDocument();
    expect(screen.getByTestId("pomodoro-sessions-today")).toBeEmptyDOMElement();
    expect(screen.queryByTestId("pomodoro-focus-telemetry")).not.toBeInTheDocument();
    expect(screen.getByTestId("bento-widget-modelQuota")).toHaveTextContent("暂无使用记录");

    expect(screen.queryByTestId("home-quick-import-card")).not.toBeInTheDocument();
    expect(screen.queryByTestId("home-stage-launcher-preview")).not.toBeInTheDocument();
  });

  it("formats local YYYY-MM-DD (avoiding UTC midnight shift) and passes local date to home_today_tasks", async () => {
    const localMidnightPlus30m = new Date(2026, 11, 10, 0, 30, 0);
    expect(formatLocalDateYmd(localMidnightPlus30m)).toBe("2026-12-10");
    expect(formatPlanLocalDateYmd(localMidnightPlus30m)).toBe("2026-12-10");

    let requestedDate: string | null | undefined;
    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") {
        requestedDate = (args as { date?: string | null })?.date;
        return [];
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);
    await screen.findByTestId("home-today-tasks-card");
    await waitFor(() => expect(requestedDate).toBe(formatLocalDateYmd()));
  });

  it("renders dynamic time-of-day greetings, button-only intent pills, and preserves singleton Today's Tasks heading", async () => {
    mockIPC((cmd) => {
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    vi.useFakeTimers({ shouldAdvanceTime: true });

    vi.setSystemTime(new Date(2026, 11, 13, 9, 15, 0));
    const first = renderWithProviders(<HomePage />);
    expect(screen.getByTestId("home-hero-greeting")).toHaveTextContent(
      "上午好，今天想学点什么？",
    );
    for (const pillId of [
      "home-pill-importCourseware",
      "home-pill-reviewStudio",
      "home-pill-quickClip",
      "home-pill-newPlan",
    ]) {
      expect(screen.getByTestId(pillId).tagName).toBe("BUTTON");
    }
    const ideas = screen.getByRole("button", { name: "更多灵感" });
    expect(screen.getByTestId("home-starter-reviewGuide")).not.toBeVisible();
    fireEvent.click(ideas);
    expect(ideas).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("home-starter-reviewGuide")).toBeVisible();
    // Singleton exact text invariant required by E2E m0_baseline & m5_views
    expect(screen.getAllByText("今日任务")).toHaveLength(1);
    first.unmount();

    vi.setSystemTime(new Date(2026, 11, 13, 14, 30, 0));
    const second = renderWithProviders(<HomePage />);
    expect(screen.getByTestId("home-hero-greeting")).toHaveTextContent(
      "下午好，接着学些什么？",
    );
    second.unmount();

    vi.setSystemTime(new Date(2026, 11, 13, 21, 0, 0));
    renderWithProviders(<HomePage />);
    expect(screen.getByTestId("home-hero-greeting")).toHaveTextContent(
      "晚上好，想回顾些什么？",
    );
  });

  it("filters courses, materials, plans, and artifacts live in Command Composer and jumps to target route", async () => {
    const course: Course = {
      id: "c-alg",
      title: "Algorithms Studio",
      description: "Graph & DP algorithms",
      isImplicit: false,
      materialCount: 1,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const material: Material = {
      id: "m-dp",
      courseId: "c-alg",
      kind: "pdf",
      title: "Dynamic Programming Lecture",
      filePath: "C:\\docs\\dp.pdf",
      sha256: "abc",
      pageCount: 42,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const plan: StudyPlan = {
      id: "p-alg",
      title: "Algorithms Final Sprint",
      goal: "Dynamic programming mastery",
      deadline: null,
      courseId: "c-alg",
      materialIds: ["m-dp"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const artifact: ArtifactSummary = {
      id: "a-dp",
      courseId: "c-alg",
      materialId: "m-dp",
      planId: null,
      taskId: null,
      skillId: "review.guide",
      stage: "review",
      outputType: "markdown",
      title: "Dynamic Programming Cheat Sheet",
      outLang: "zh-CN",
      detailTier: "standard",
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "course_list") return [course];
      if (cmd === "material_list") return [material];
      if (cmd === "plan_list") return [plan];
      if (cmd === "artifacts_list") return [artifact];
      if (cmd === "home_today_tasks") return [];
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "dark",
          roles: { main: { providerId: "prov-ds", model: "deepseek-chat" } },
        };
      }
      return undefined;
    });

    renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="reader"
          path="/reader/:materialId"
          element={<div data-testid="reader-destination">Reader Open</div>}
        />,
      ],
    });

    expect(await screen.findByTestId("home-context-model-ready")).toHaveTextContent(
      "主模型：deepseek-chat",
    );

    const input = screen.getByTestId("home-command-input");
    fireEvent.change(input, { target: { value: "Dynamic" } });

    await screen.findByTestId("home-composer-results");
    expect(screen.getByTestId("home-composer-result-material-m-dp")).toBeInTheDocument();
    expect(screen.getByTestId("home-composer-result-plan-p-alg")).toBeInTheDocument();
    expect(screen.getByTestId("home-composer-result-artifact-a-dp")).toBeInTheDocument();

    const lastResult = screen.getByTestId("home-composer-result-artifact-a-dp").parentElement!;
    const reveal = vi.fn();
    lastResult.scrollIntoView = reveal;
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(reveal).toHaveBeenCalledWith({ block: "nearest" });

    fireEvent.click(screen.getByTestId("home-composer-result-material-m-dp"));
    expect(await screen.findByTestId("reader-destination")).toBeInTheDocument();
  });

  it("detects https:// URLs in Command Composer and opens QuickClipModal prefilled in URL mode, plus handles prefill CustomEvent", async () => {
    const onboardingSpy = vi.fn();
    window.addEventListener(OPEN_ONBOARDING_EVENT, onboardingSpy);

    mockIPC((cmd) => {
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="settings"
          path="/settings"
          element={<div data-testid="settings-destination">Settings</div>}
        />,
      ],
    });

    const input = await screen.findByTestId("home-command-input");
    fireEvent.change(input, {
      target: { value: "https://example.org/course" },
    });

    expect(await screen.findByTestId("home-composer-url-badge")).toHaveTextContent(
      "已识别网页链接 · 按回车一键剪藏",
    );

    fireEvent.keyDown(input, { key: "Enter" });

    expect(await screen.findByTestId("quick-clip-modal")).toBeInTheDocument();
    expect(screen.getByTestId("quick-clip-tab-url")).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByTestId("quick-clip-url-input")).toHaveValue(
      "https://example.org/course",
    );

    // Verify window CustomEvent prefill updates QuickClipModal URL seamlessly
    act(() => {
      window.dispatchEvent(
        new CustomEvent(QUICK_CLIP_PREFILL_EVENT, {
          detail: { url: "https://knowstar.dev/guide" },
        }),
      );
    });
    expect(screen.getByTestId("quick-clip-url-input")).toHaveValue(
      "https://knowstar.dev/guide",
    );

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("quick-clip-modal")).not.toBeInTheDocument(),
    );

    // Clicking unset model status dispatches OPEN_ONBOARDING_EVENT and navigates to /settings
    fireEvent.click(screen.getByTestId("home-context-model-unset"));
    expect(onboardingSpy).toHaveBeenCalledTimes(1);
    expect(await screen.findByTestId("settings-destination")).toBeInTheDocument();

    window.removeEventListener(OPEN_ONBOARDING_EVENT, onboardingSpy);
  });

  it("recovers from corrupt localStorage JSON, toggles Bento <-> Classic modes, and toggles/resets individual Bento widgets", async () => {
    window.localStorage.setItem(UI_STYLE_STORAGE_KEY, "{corrupt-json!!!");

    const tasks: PlanDailyTaskView[] = [
      {
        id: "dt-pulse",
        planId: "p1",
        planTitle: "Linear Algebra",
        courseId: null,
        kpId: null,
        kpTitle: null,
        stage: "review",
        title: "Review Eigenvalues",
        scheduledDate: "2026-12-13",
        ord: 0,
        completed: true,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "home_today_tasks") return tasks;
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />);

    expect(screen.getByTestId("home-hero-greeting").closest(".ks-glass-chrome")).toBeNull();
    expect(screen.getByTestId("home-command-composer")).toBeVisible();
    expect(await screen.findByTestId("home-bento-grid")).toBeInTheDocument();
    expect(document.documentElement.dataset.widgetStyle).toBe("bento");
    expect(screen.getByTestId("bento-widget-todayPulse")).toHaveTextContent(
      "今日进度",
    );
    expect(await screen.findByTestId("bento-today-pulse-ring")).toBeInTheDocument();
    expect(screen.getByTestId("home-context-today")).toHaveTextContent("今日任务 1/1");
    expect(screen.getByTestId("bento-widget-todayPulse")).toHaveTextContent("100%");
    expect(screen.getByTestId("bento-widget-pomodoro")).toBeInTheDocument();
    expect(screen.getByTestId("bento-widget-libraryTelemetry")).toBeInTheDocument();
    expect(screen.getByTestId("bento-widget-modelQuota")).toBeInTheDocument();
    expect(screen.getByTestId("bento-widget-activePipeline")).toBeInTheDocument();

    // Toggle individual widgets in customizer popover
    fireEvent.click(screen.getByTestId("home-bento-customize-btn"));
    expect(await screen.findByTestId("home-bento-customize-popover")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("home-widget-toggle-todayPulse"));
    fireEvent.click(screen.getByTestId("home-widget-toggle-libraryTelemetry"));
    expect(screen.queryByTestId("bento-widget-todayPulse")).not.toBeInTheDocument();
    expect(screen.queryByTestId("bento-widget-libraryTelemetry")).not.toBeInTheDocument();

    // Reset widgets restores all 5 tiles
    fireEvent.click(screen.getByTestId("home-bento-reset-btn"));
    expect(screen.getByTestId("bento-widget-todayPulse")).toBeInTheDocument();
    expect(screen.getByTestId("bento-widget-libraryTelemetry")).toBeInTheDocument();

    // Switch to Classic mode hides Bento grid while preserving primary dashboard cards
    fireEvent.click(screen.getByTestId("home-style-classic"));
    expect(document.documentElement.dataset.widgetStyle).toBe("classic");
    expect(screen.queryByTestId("home-bento-grid")).not.toBeInTheDocument();
    expect(screen.getByTestId("home-today-tasks-card")).toBeInTheDocument();
    expect(screen.getByTestId("home-study-plans-card")).toBeInTheDocument();

    // Switch back to Bento mode
    fireEvent.click(screen.getByTestId("home-style-bento"));
    expect(document.documentElement.dataset.widgetStyle).toBe("bento");
    expect(screen.getByTestId("home-bento-grid")).toBeInTheDocument();
  });

  it("runs Pomodoro 25m/45m/15m presets, pause/resume/reset, 1s completion session increment, and pipeline launchers", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(new Date(2026, 11, 13, 10, 0, 0));

    mockIPC((cmd) => {
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      if (cmd === "task_list") {
        return [
          {
            id: "t-run-1",
            kind: "skill",
            skillId: "review.guide",
            scopeKind: "course",
            scopeId: "c1",
            title: "Generating review guide",
            status: "running",
            totalSteps: 3,
            completedSteps: 1,
            progressPct: 33,
            actualPromptTokens: 100,
            actualCompletionTokens: 50,
            actualCostCny: 0.01,
            errorCode: null,
            errorMessage: null,
            artifactId: null,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      return undefined;
    });

    renderWithProviders(<HomePage />);

    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("25:00");

    fireEvent.click(screen.getByTestId("pomodoro-preset-45"));
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("45:00");

    fireEvent.click(screen.getByTestId("pomodoro-preset-15"));
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("15:00");

    // Start 15m timer, advance 5s, pause, resume, and complete full 15m
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    expect(screen.getByTestId("pomodoro-start-pause-btn")).toHaveTextContent("暂停");

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("14:55");

    // Pause
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    expect(screen.getByTestId("pomodoro-start-pause-btn")).toHaveTextContent("继续");

    // Resume and advance past remaining 14m55s to completion
    fireEvent.click(screen.getByTestId("pomodoro-start-pause-btn"));
    act(() => {
      vi.advanceTimersByTime(15 * 60 * 1000);
    });

    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("00:00");
    expect(screen.getByTestId("pomodoro-sessions-today")).toHaveTextContent(
      "今日已完成 1 轮",
    );

    // Reset returns countdown to 15:00 while preserving today's completed count
    fireEvent.click(screen.getByTestId("pomodoro-reset-btn"));
    expect(screen.getByTestId("pomodoro-countdown")).toHaveTextContent("15:00");
    expect(screen.getByTestId("pomodoro-sessions-today")).toHaveTextContent(
      "今日已完成 1 轮",
    );

    // Pipeline launchers: Task Queue & Obsidian Sync
    await waitFor(() =>
      expect(screen.getByTestId("bento-widget-activePipeline")).toHaveTextContent(
        "1 个任务运行中",
      ),
    );
    fireEvent.click(screen.getByTestId("bento-pipeline-tasks-btn"));
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);

    fireEvent.click(screen.getByTestId("bento-pipeline-obsidian-btn"));
    expect(await screen.findByTestId("obsidian-sync-modal")).toBeInTheDocument();
  });

  it("uses home_dashboard_summary for counts and avoids full material_list/artifacts_list/task_list fetches", async () => {
    const invokedCommands: string[] = [];
    const recentMaterial: Material = {
      id: "m-recent-1",
      courseId: "c-1",
      kind: "pdf",
      title: "Quantum Mechanics Summary",
      filePath: "C:\\docs\\qm.pdf",
      sha256: "sha-qm",
      pageCount: 24,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 2000,
    };
    const recentArtifact: ArtifactSummary = {
      id: "a-recent-1",
      courseId: "c-1",
      materialId: "m-recent-1",
      planId: null,
      taskId: null,
      skillId: "ks.review.guide",
      stage: "review",
      outputType: "markdown",
      title: "Quantum Review Sheet",
      outLang: "zh-CN",
      detailTier: "standard",
      createdAt: 1000,
      updatedAt: 2000,
    };

    mockIPC((cmd) => {
      invokedCommands.push(cmd);
      if (cmd === "home_dashboard_summary") {
        return {
          coursesCount: 4,
          materialsCount: 42,
          plansCount: 3,
          artifactsCount: 19,
          activeTasksCount: 2,
          dueReviewCardsCount: 8,
          recentMaterials: [recentMaterial],
          recentArtifacts: [recentArtifact],
        };
      }
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />);

    // Aggregate counts render directly from home_dashboard_summary (4 + 42 + 3 + 19 = 68 total assets)
    await waitFor(() => {
      expect(screen.getByTestId("bento-widget-libraryTelemetry")).toHaveTextContent("68");
      expect(screen.getByTestId("bento-widget-libraryTelemetry")).toHaveTextContent("42");
      expect(screen.getByTestId("bento-widget-libraryTelemetry")).toHaveTextContent("19");
      expect(screen.getByTestId("bento-widget-activePipeline")).toHaveTextContent("2 个任务运行中");
    });

    // Full-table scans must NOT be triggered when home_dashboard_summary succeeded
    expect(invokedCommands).toContain("home_dashboard_summary");
    expect(invokedCommands).not.toContain("material_list");
    expect(invokedCommands).not.toContain("artifacts_list");
    expect(invokedCommands).not.toContain("task_list");

    // Recent materials/artifacts from summary remain searchable in Command Composer
    fireEvent.change(screen.getByTestId("home-command-input"), {
      target: { value: "Quantum" },
    });
    expect(await screen.findByTestId("home-composer-result-material-m-recent-1")).toBeInTheDocument();
    expect(screen.getByTestId("home-composer-result-artifact-a-recent-1")).toBeInTheDocument();
  });

  it("surfaces dueReviewCardsCount pill in todayPulse, preserves singleton '今日任务', and navigates to course/plan/studio review destination", async () => {
    const course: Course = {
      id: "c-review",
      title: "Probability Theory",
      description: null,
      isImplicit: false,
      materialCount: 2,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const plan: StudyPlan = {
      id: "p-review",
      title: "Probability Final Plan",
      goal: null,
      deadline: null,
      courseId: null,
      materialIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };

    let activeCourses: Course[] = [course];
    let activePlans: StudyPlan[] = [plan];
    let dueCount = 0;

    mockIPC((cmd) => {
      if (cmd === "home_dashboard_summary") {
        return {
          coursesCount: activeCourses.length,
          materialsCount: 2,
          plansCount: activePlans.length,
          artifactsCount: 1,
          activeTasksCount: 0,
          dueReviewCardsCount: dueCount,
          recentMaterials: [],
          recentArtifacts: [],
        };
      }
      if (cmd === "course_list") return activeCourses;
      if (cmd === "plan_list") return activePlans;
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    // 1. Hidden when dueReviewCardsCount === 0
    const zeroRender = renderWithProviders(<HomePage />);
    await screen.findByTestId("bento-widget-todayPulse");
    expect(screen.queryByTestId("bento-due-reviews-btn")).not.toBeInTheDocument();
    zeroRender.unmount();

    // 2. When dueReviewCardsCount > 0 and course exists -> jumps to /courses/:id?tab=review
    dueCount = 7;
    const courseRender = renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="course-dest"
          path="/courses/:courseId"
          element={<RouteProbe testId="due-review-dest" />}
        />,
      ],
    });
    const dueBtn = await screen.findByTestId("bento-due-reviews-btn");
    expect(dueBtn.tagName).toBe("BUTTON");
    expect(dueBtn).toHaveTextContent("7 张到期闪卡 · 去复习");
    expect(screen.getAllByText("今日任务")).toHaveLength(1);
    fireEvent.click(dueBtn);
    expect(await screen.findByTestId("due-review-dest")).toHaveTextContent(
      "/courses/c-review?tab=review",
    );
    courseRender.unmount();

    // 3. When no explicit course exists -> falls back to /plans/:id?tab=review, then /review-studio
    activeCourses = [];
    const planRender = renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="plan-dest"
          path="/plans/:planId"
          element={<RouteProbe testId="due-review-plan-dest" />}
        />,
      ],
    });
    fireEvent.click(await screen.findByTestId("bento-due-reviews-btn"));
    expect(await screen.findByTestId("due-review-plan-dest")).toHaveTextContent(
      "/plans/p-review?tab=review",
    );
    planRender.unmount();

    activePlans = [];
    renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="studio-dest"
          path="/review-studio"
          element={<RouteProbe testId="due-review-studio-dest" />}
        />,
      ],
    });
    fireEvent.click(await screen.findByTestId("bento-due-reviews-btn"));
    expect(await screen.findByTestId("due-review-studio-dest")).toHaveTextContent(
      "/review-studio",
    );
  });

  it("preserves kpId deep-links on practice Today's Tasks and shares navigation/search-param helpers", async () => {
    expect(stageToTab("learn")).toBe("generate");
    expect(stageToTab("practice")).toBe("practice");
    expect(buildPlanTaskDeepLink("p1", "practice", "kp-eigen")).toBe(
      "/plans/p1?tab=practice&kpId=kp-eigen",
    );
    expect(buildPlanTaskDeepLink("p1", "review", "kp-eigen")).toBe("/plans/p1?tab=review");
    expect(buildPlanTaskDeepLink("p1", "learn", null)).toBe("/plans/p1?tab=generate");
    expect(
      buildPracticeTabSearchParams(
        { source: "variant", questionId: "q9", kpId: "kp2" },
        { materialId: "m7" },
      ),
    ).toEqual({
      tab: "practice",
      materialId: "m7",
      source: "variant",
      questionId: "q9",
      kpId: "kp2",
    });

    const tasks: PlanDailyTaskView[] = [
      {
        id: "dt-prac",
        planId: "p-la",
        planTitle: "Linear Algebra Sprint",
        courseId: "c-la",
        kpId: "kp-svd",
        kpTitle: "SVD",
        stage: "practice",
        title: "Practice: SVD",
        scheduledDate: "2026-12-19",
        ord: 0,
        completed: false,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "home_today_tasks") return tasks;
      if (cmd === "plan_list") return [];
      if (cmd === "course_list") return [];
      return undefined;
    });

    renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="plan-dest"
          path="/plans/:planId"
          element={<RouteProbe testId="task-plan-dest" />}
        />,
      ],
    });

    const row = await screen.findByTestId("today-task-dt-prac");
    const openLink = row.querySelector("a")!;
    expect(openLink.getAttribute("href")).toBe("/plans/p-la?tab=practice&kpId=kp-svd");
    fireEvent.click(openLink);
    expect(await screen.findByTestId("task-plan-dest")).toHaveTextContent(
      "/plans/p-la?tab=practice&kpId=kp-svd",
    );
  });

  it("navigates via libraryTelemetry asset segments and Command Composer course/plan workspace tab chips", async () => {
    const course: Course = {
      id: "c-alg",
      title: "Algorithms Studio",
      description: "Graph & DP",
      isImplicit: false,
      materialCount: 3,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const plan: StudyPlan = {
      id: "p-alg",
      title: "Algorithms Sprint",
      goal: "DP mastery",
      deadline: null,
      courseId: "c-alg",
      materialIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "home_dashboard_summary") {
        return {
          coursesCount: 1,
          materialsCount: 3,
          plansCount: 1,
          artifactsCount: 2,
          activeTasksCount: 0,
          dueReviewCardsCount: 0,
          recentMaterials: [],
          recentArtifacts: [],
        };
      }
      if (cmd === "course_list") return [course];
      if (cmd === "plan_list") return [plan];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    // 1. libraryTelemetry deep-links (/courses, /files, /plans, /courses/:id?tab=artifacts)
    const segTargets: Array<[string, string, string]> = [
      ["bento-library-seg-courses", "/courses", "/courses"],
      ["bento-library-seg-materials", "/files", "/files"],
      ["bento-library-seg-plans", "/plans", "/plans"],
      ["bento-library-seg-artifacts", "/courses/:courseId", "/courses/c-alg?tab=artifacts"],
    ];

    for (const [testId, routePath, expectedLoc] of segTargets) {
      const view = renderWithProviders(<HomePage />, {
        path: "/",
        extraRoutes: [
          <Route
            key={testId}
            path={routePath}
            element={<RouteProbe testId={`dest-${testId}`} />}
          />,
        ],
      });
      const segBtn = await screen.findByTestId(testId);
      expect(segBtn.tagName).toBe("BUTTON");
      await waitFor(() =>
        expect(screen.getByTestId("home-context-courses")).toHaveTextContent("1"),
      );
      fireEvent.click(segBtn);
      expect(await screen.findByTestId(`dest-${testId}`)).toHaveTextContent(expectedLoc);
      view.unmount();
    }

    // 2. Command Composer course & plan quick workspace-tab chips (?tab=practice, ?tab=review, ?tab=mistakes)
    renderWithProviders(<HomePage />, {
      path: "/",
      extraRoutes: [
        <Route
          key="course-tab"
          path="/courses/:courseId"
          element={<RouteProbe testId="composer-chip-dest" />}
        />,
        <Route
          key="plan-tab"
          path="/plans/:planId"
          element={<RouteProbe testId="composer-chip-plan-dest" />}
        />,
      ],
    });

    const input = await screen.findByTestId("home-command-input");
    fireEvent.change(input, { target: { value: "Algorithms" } });
    await screen.findByTestId("home-composer-results");

    const coursePracticeChip = screen.getByTestId("home-composer-chip-course-c-alg-practice");
    const planMistakesChip = screen.getByTestId("home-composer-chip-plan-p-alg-mistakes");
    expect(coursePracticeChip.tagName).toBe("BUTTON");
    expect(coursePracticeChip.parentElement?.closest("button")).toBeNull();
    expect(planMistakesChip.tagName).toBe("BUTTON");

    fireEvent.click(planMistakesChip);
    expect(await screen.findByTestId("composer-chip-plan-dest")).toHaveTextContent(
      "/plans/p-alg?tab=mistakes",
    );
  });
});
