import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { useErrorText } from "@/lib/errors";
import { initI18n } from "@/i18n";
import { mockDialogOpen, mockDialogSave, mockInvoke, mockState, resetMockState } from "./setup";

function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  void preloadRouteForPathname(initialRoute);
  void router.navigate(initialRoute);
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

describe("M0 Baseline Frontend E2E", () => {
  it("T1-M0-02: AppShell renders all navigation links and navigates across hash routes", async () => {
    resetMockState();
    renderApp("/");

    expect(await screen.findByText("今日任务")).toBeInTheDocument();
    const sidebar = await screen.findByTestId("app-sidebar");
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    await screen.findByTestId("nav-learning-sublinks");
    expect(screen.getByRole("link", { name: "课程" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "学习计划" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "技能" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "AI 助手" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "设置" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "设置" }));
    expect(await screen.findByText("界面语言")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "AI 助手" }));
    expect(await screen.findByRole("searchbox", { name: "搜索对话" })).toBeInTheDocument();
  });

  it("T1-M0-03: Bilingual zh-CN <-> en-US toggle and light <-> dark theme toggle persist via IPC", async () => {
    resetMockState();
    await initI18n("zh-CN");
    renderApp("/");

    expect(await screen.findByText("今日任务")).toBeInTheDocument();

    const langBtn = screen.getByTitle("切换语言");
    await waitFor(() => expect(langBtn).not.toBeDisabled());
    fireEvent.click(langBtn);

    expect(await screen.findByText("Today's Tasks")).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("en-US");
    expect(mockState.settings.uiLang).toBe("en-US");

    const themeBtn = screen.getByTitle("Toggle theme");
    fireEvent.click(themeBtn);
    await waitFor(() => expect(document.documentElement.classList.contains("dark")).toBe(true));
    expect(mockState.settings.theme).toBe("dark");
  });

  it("T1-M0-05: Settings provider/models/about tabs & Playground streaming flow work end-to-end against mocked IPC", async () => {
    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    });
    await initI18n("en-US");
    renderApp("/settings?tab=models");

    // Add DeepSeek provider
    fireEvent.click(await screen.findByRole("button", { name: /Add provider/i }));
    const keyInput = screen.getByLabelText("API key");
    fireEvent.change(keyInput, { target: { value: "sk-e2e-test" } });
    fireEvent.submit(keyInput.closest("form")!);

    expect(await screen.findByText("https://api.deepseek.com")).toBeInTheDocument();
    expect((await screen.findAllByText("deepseek-chat")).length).toBeGreaterThanOrEqual(1);

    // Assign main role
    const mainSelect = screen.getByLabelText("Main model") as HTMLSelectElement;
    const optVal = Array.from(mainSelect.options).find((o) => o.text === "deepseek-chat")?.value ?? "";
    expect(optVal).not.toBe("");
    fireEvent.change(mainSelect, { target: { value: optVal } });

    // Check About tab sidecar ping
    fireEvent.click(screen.getByRole("button", { name: "About" }));
    fireEvent.click(await screen.findByRole("button", { name: "Check" }));
    expect(await screen.findByText(/Running: v0\.1\.0 \(Python 3\.12\.14\)/)).toBeInTheDocument();

    // Navigate to Playground and stream response
    fireEvent.click(screen.getByRole("link", { name: "AI Assistant" }));
    const textarea = await screen.findByPlaceholderText(/Ask something/i);
    fireEvent.change(textarea, { target: { value: "Hello KnowStar" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText("Mock response ready.")).toBeInTheDocument();
    expect(await screen.findByTestId("tutor-send-btn")).toBeInTheDocument();
    expect(screen.queryByText(/completion tokens/i)).not.toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "tutor_session_create",
      expect.objectContaining({ input: expect.objectContaining({ scopeType: "global" }) }),
    );
    expect(mockInvoke).toHaveBeenCalledWith(
      "tutor_send",
      expect.objectContaining({ input: expect.objectContaining({ role: "main" }) }),
    );
  });

  it("T2-M0-06: useErrorText translates known codes, falls back to errors.unknown, and handles empty message", async () => {
    await initI18n("en-US");

    function ErrorProbe({ err }: { err: unknown }) {
      const errorText = useErrorText();
      return <div data-testid="probe">{errorText(err)}</div>;
    }

    const { rerender } = render(<ErrorProbe err={{ code: "auth", message: "bad token" }} />);
    expect(screen.getByTestId("probe")).toHaveTextContent("Authentication failed. Check your API key: bad token");

    rerender(<ErrorProbe err={{ code: "non_existent_code_xyz", message: "" }} />);
    expect(screen.getByTestId("probe")).toHaveTextContent(/^Unknown error$/);
  });

  it("T1-M6-06: OnboardingModal 3-step flow, reopen from GeneralSettings, diagnostics export, and updater fallback", async () => {
    resetMockState({
      settings: {
        uiLang: "zh-CN",
        outputLang: null,
        theme: "light",
        roles: {},
        onboardingCompleted: false,
      },
      providers: [],
    });
    await initI18n("zh-CN");
    renderApp("/");

    const modal = await screen.findByTestId("onboarding-modal");
    expect(modal.querySelector("h2")?.textContent).not.toBe("欢迎使用 KnowStar");

    // Step 1 -> Step 2
    expect(screen.getByTestId("onboarding-step-1")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));

    // Step 2: Configure DeepSeek API key, save & test -> Step 3
    expect(await screen.findByTestId("onboarding-step-2")).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("onboarding-api-key"), {
      target: { value: "sk-onb-m6-e2e" },
    });
    fireEvent.click(screen.getByTestId("onboarding-test-save-btn"));
    expect(await screen.findByTestId("onboarding-test-success")).toBeInTheDocument();
    expect(mockState.settings.roles.main?.model).toBe("deepseek-chat");

    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    expect(await screen.findByTestId("onboarding-step-3")).toBeInTheDocument();

    // Step 3: Import first material and finish onboarding
    mockDialogOpen.mockResolvedValueOnce("C:\\fixtures\\onb-intro.pdf");
    fireEvent.click(screen.getByTestId("onboarding-import-btn"));
    expect(await screen.findByTestId("onboarding-import-success")).toHaveTextContent(
      "onb-intro.pdf",
    );
    fireEvent.click(screen.getByTestId("onboarding-finish-btn"));
    await waitFor(() => expect(screen.queryByTestId("onboarding-modal")).not.toBeInTheDocument());
    expect(mockState.settings.onboardingCompleted).toBe(true);

    // Navigate to settings -> reopen onboarding, export diagnostics, check updates
    fireEvent.click(screen.getByRole("link", { name: "设置" }));
    fireEvent.click(await screen.findByTestId("settings-reopen-onboarding"));
    expect(await screen.findByTestId("onboarding-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("onboarding-close-btn"));
    await waitFor(() => expect(screen.queryByTestId("onboarding-modal")).not.toBeInTheDocument());

    mockDialogSave.mockResolvedValue("C:\\tmp\\knowstar-diag.zip");
    fireEvent.click(screen.getByTestId("settings-export-diagnostics"));
    expect(await screen.findByTestId("settings-diagnostics-success")).toHaveTextContent(
      "knowstar-diag.zip",
    );

    fireEvent.click(screen.getByTestId("settings-check-updates"));
    expect(await screen.findByTestId("settings-update-status")).toHaveTextContent(
      "当前构建未启用在线更新",
    );
  });
});
