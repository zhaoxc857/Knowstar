import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppShell } from "@/app/AppShell";
import { OnboardingModal } from "./OnboardingModal";
import i18n from "@/i18n";
import type { AppSettings, ProviderView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

describe("M6-B OnboardingModal 3-step flow & AppShell gating", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("walks all 3 onboarding steps and persists onboardingCompleted: true on finish", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    const providers: ProviderView[] = [];
    const onClose = vi.fn();
    vi.mocked(open).mockResolvedValue("C:\\fixtures\\intro.pdf");

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return providers;
      if (cmd === "provider_upsert") {
        const input = (args as { input: { name: string; kind: ProviderView["kind"]; baseUrl: string } }).input;
        const created: ProviderView = {
          id: "prov-ds-1",
          name: input.name,
          kind: input.kind,
          baseUrl: input.baseUrl,
          hasKey: true,
          models: [],
        };
        providers.push(created);
        return created;
      }
      if (cmd === "provider_test") {
        return { latencyMs: 35, modelCount: 2 };
      }
      if (cmd === "material_import") {
        return {
          id: "mat-onb-1",
          courseId: "c-imp",
          kind: "pdf",
          title: "intro.pdf",
          filePath: "C:\\fixtures\\intro.pdf",
          sha256: "a".repeat(64),
          pageCount: 3,
          parseStatus: "ready",
          lang: "en",
          visionUsed: false,
          visionSkippedReason: null,
          warnings: [],
          createdAt: 1000,
          updatedAt: 1000,
        };
      }
      return undefined;
    });

    renderWithProviders(<OnboardingModal isOpen onClose={onClose} />);

    const modal = await screen.findByTestId("onboarding-modal");
    expect(modal).toBeInTheDocument();

    // Heading must NOT collide with HomePage "欢迎使用 KnowStar" / "Welcome to KnowStar"
    const heading = modal.querySelector("h2");
    expect(heading?.textContent).not.toBe("欢迎使用 KnowStar");
    expect(heading?.textContent).not.toBe("Welcome to KnowStar");

    // Step 1 -> Step 2
    expect(screen.getByTestId("onboarding-step-1")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));

    // Step 2: DeepSeek preset + test & save
    expect(await screen.findByTestId("onboarding-step-2")).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("onboarding-api-key"), {
      target: { value: "sk-onb-test-123" },
    });
    fireEvent.click(screen.getByTestId("onboarding-test-save-btn"));
    expect(await screen.findByTestId("onboarding-test-success")).toBeInTheDocument();
    expect(settings.roles.main?.model).toBe("deepseek-chat");

    // Step 2 -> Step 3
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    expect(await screen.findByTestId("onboarding-step-3")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("onboarding-import-btn"));
    expect(await screen.findByTestId("onboarding-import-success")).toHaveTextContent("intro.pdf");

    // Finish persists onboardingCompleted: true
    fireEvent.click(screen.getByTestId("onboarding-finish-btn"));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(settings.onboardingCompleted).toBe(true);
  });

  it("does NOT auto-open when onboardingCompleted is undefined or a provider already hasKey, and skip persists onboardingCompleted: true", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: undefined,
    };

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "usage_summary") {
        return {
          totalRequests: 0,
          totalPromptTokens: 0,
          totalCompletionTokens: 0,
          todayRequests: 0,
          todayPromptTokens: 0,
          todayCompletionTokens: 0,
          todayCostCny: 0,
          totalCostCny: 0,
          byProvider: [],
        };
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<AppShell />, { route: "/", path: "/" });
    await screen.findByTestId("sidebar-tasks-trigger");
    expect(screen.queryByTestId("onboarding-modal")).not.toBeInTheDocument();
    unmount();

    // Now test onboardingCompleted === false with skip button
    settings = { ...settings, onboardingCompleted: false };
    renderWithProviders(<AppShell />, { route: "/", path: "/" });
    await screen.findByTestId("onboarding-modal");
    fireEvent.click(screen.getByTestId("onboarding-skip-btn"));
    await waitFor(() => expect(screen.queryByTestId("onboarding-modal")).not.toBeInTheDocument());
    expect(settings.onboardingCompleted).toBe(true);
  });

  it("keeps auto-opened OnboardingModal mounted through Step 2 provider save (hasKey: true) until Step 3 Finish", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    const providers: ProviderView[] = [];
    vi.mocked(open).mockResolvedValue("C:\\fixtures\\step3.pdf");

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return providers;
      if (cmd === "task_list") return [];
      if (cmd === "usage_summary") {
        return {
          totalRequests: 0,
          totalPromptTokens: 0,
          totalCompletionTokens: 0,
          todayRequests: 0,
          todayPromptTokens: 0,
          todayCompletionTokens: 0,
          todayCostCny: 0,
          totalCostCny: 0,
          byProvider: [],
        };
      }
      if (cmd === "provider_upsert") {
        const input = (args as { input: { name: string; kind: ProviderView["kind"]; baseUrl: string } }).input;
        const created: ProviderView = {
          id: "prov-latch-1",
          name: input.name,
          kind: input.kind,
          baseUrl: input.baseUrl,
          hasKey: true,
          models: [],
        };
        providers.push(created);
        return created;
      }
      if (cmd === "provider_test") {
        return { latencyMs: 28, modelCount: 2 };
      }
      return undefined;
    });

    renderWithProviders(<AppShell />, { route: "/", path: "/" });

    await screen.findByTestId("onboarding-modal");
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    expect(await screen.findByTestId("onboarding-step-2")).toBeInTheDocument();

    fireEvent.change(screen.getByTestId("onboarding-api-key"), {
      target: { value: "sk-latch-test-123" },
    });
    fireEvent.click(screen.getByTestId("onboarding-test-save-btn"));

    // Must remain mounted after providers_list refetches with hasKey: true
    expect(await screen.findByTestId("onboarding-test-success")).toBeInTheDocument();
    expect(screen.getByTestId("onboarding-modal")).toBeInTheDocument();

    // Advance to Step 3 and finish
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    expect(await screen.findByTestId("onboarding-step-3")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("onboarding-finish-btn"));
    await waitFor(() => expect(screen.queryByTestId("onboarding-modal")).not.toBeInTheDocument());
    expect(settings.onboardingCompleted).toBe(true);
  });

  it("reuses the saved provider id when retrying Save & Test after providerTest fails", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    const providers: ProviderView[] = [];
    const upsertCalls: Array<{ id?: string; name: string; baseUrl: string }> = [];
    let testAttempt = 0;

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return providers;
      if (cmd === "provider_upsert") {
        const input = (
          args as {
            input: { id?: string; name: string; kind: ProviderView["kind"]; baseUrl: string };
          }
        ).input;
        upsertCalls.push({ id: input.id, name: input.name, baseUrl: input.baseUrl });
        if (input.id) {
          const existing = providers.find((p) => p.id === input.id);
          if (!existing) throw { code: "provider_not_found", message: input.id };
          existing.name = input.name;
          existing.baseUrl = input.baseUrl;
          existing.hasKey = true;
          return existing;
        }
        const created: ProviderView = {
          id: "p1",
          name: input.name,
          kind: input.kind,
          baseUrl: input.baseUrl,
          hasKey: true,
          models: [],
        };
        providers.push(created);
        return created;
      }
      if (cmd === "provider_test") {
        testAttempt += 1;
        if (testAttempt === 1) {
          throw { code: "network", message: "Transient failure" };
        }
        return { latencyMs: 24, modelCount: 2 };
      }
      return undefined;
    });

    renderWithProviders(<OnboardingModal isOpen onClose={vi.fn()} />);

    await screen.findByTestId("onboarding-step-1");
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    await screen.findByTestId("onboarding-step-2");

    fireEvent.change(screen.getByTestId("onboarding-api-key"), {
      target: { value: "sk-retry-123" },
    });
    fireEvent.click(screen.getByTestId("onboarding-test-save-btn"));

    expect(await screen.findByTestId("onboarding-error")).toBeInTheDocument();
    expect(upsertCalls).toHaveLength(1);
    expect(upsertCalls[0].id).toBeUndefined();

    // Retry Save & Test: must pass id: "p1" and not create a duplicate provider
    fireEvent.click(screen.getByTestId("onboarding-test-save-btn"));
    expect(await screen.findByTestId("onboarding-test-success")).toBeInTheDocument();
    expect(upsertCalls).toHaveLength(2);
    expect(upsertCalls[1].id).toBe("p1");
    expect(providers).toHaveLength(1);
  });
});
