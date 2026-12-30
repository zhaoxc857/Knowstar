import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppShell } from "@/app/AppShell";
import { OnboardingModal } from "./OnboardingModal";
import i18n from "@/i18n";
import {
  ANTHROPIC_BASE_URL,
  GEMINI_BASE_URL,
  OLLAMA_BASE_URL,
  type AppSettings,
  type ProviderView,
} from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

describe("M6-B OnboardingModal 3-step flow & AppShell gating", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("handles a plan connection without submitting a hidden API key or replacing an existing role", async () => {
    const upsert = vi.fn();
    const login = vi.fn();
    const plan: ProviderView = {
      id: "plan", name: "ChatGPT", kind: "chatgpt", baseUrl: "https://api.openai.com/v1",
      hasKey: true, chatgpt: { connected: true, planEnabled: true, email: "demo@example.invalid" },
      models: [{ id: "model-a", displayName: "Model A", caps: { vision: false, json: true, tools: true, reasoning: false } }],
    };
    const settings: AppSettings = {
      uiLang: "zh-CN", outputLang: null, theme: "light",
      roles: { main: { providerId: "existing", model: "original" } },
    };
    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "providers_list") return [];
      if (cmd === "provider_upsert") return upsert(args);
      if (cmd === "chatgpt_sign_in") {
        login(args);
        return plan;
      }
      return undefined;
    });
    const key = "knowstar.chatgpt.planWelcomeSeen";
    window.localStorage.setItem(key, "1");
    try {
      renderWithProviders(<OnboardingModal isOpen onClose={vi.fn()} />);
      fireEvent.click(await screen.findByTestId("onboarding-next-btn"));
      fireEvent.change(await screen.findByTestId("onboarding-api-key"), { target: { value: "demo" } });
      fireEvent.click(screen.getByTestId("onboarding-preset-chatgpt"));
      expect(screen.queryByTestId("onboarding-api-key")).not.toBeInTheDocument();
      fireEvent.click(await screen.findByRole("button", { name: /使用 ChatGPT 继续|Continue with ChatGPT/ }));
      expect(await screen.findByText("Model A")).toBeInTheDocument();
      expect(login).toHaveBeenCalledWith({ id: null });
      fireEvent.click(screen.getByTestId("onboarding-next-btn"));
      expect(await screen.findByTestId("onboarding-step-3")).toBeInTheDocument();
      expect(upsert).not.toHaveBeenCalled();
      expect(settings.roles.main?.providerId).toBe("existing");
    } finally {
      window.localStorage.removeItem(key);
    }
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
    const imported: unknown[] = [];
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
        imported.push(args);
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
    fireEvent.click(screen.getByTestId("onboarding-import-btn"));
    expect(await screen.findByTestId("onboarding-import-success")).toHaveTextContent("intro.pdf");
    expect(imported).toEqual([expect.objectContaining({enableVision:false,courseId:null})]);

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

  it("supports Anthropic and Gemini presets and auto-saves + fetches models on Step 2 Next when API key is filled", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    const fetchedProviderIds: string[] = [];
    const upsertedKinds: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return [];
      if (cmd === "provider_upsert") {
        const input = (
          args as { input: { name: string; kind: ProviderView["kind"]; baseUrl: string } }
        ).input;
        upsertedKinds.push(input.kind);
        return {
          id: "prov-gem-auto",
          name: input.name,
          kind: input.kind,
          baseUrl: input.baseUrl,
          hasKey: true,
          models: [],
        } satisfies ProviderView;
      }
      if (cmd === "provider_fetch_models") {
        fetchedProviderIds.push((args as { id: string }).id);
        return [
          {
            id: "gemini-2.5-flash",
            caps: { vision: true, json: true, tools: true, reasoning: true },
          },
        ];
      }
      if (cmd === "provider_test") {
        return { latencyMs: 18, modelCount: 1 };
      }
      return undefined;
    });

    renderWithProviders(<OnboardingModal isOpen onClose={vi.fn()} />);

    await screen.findByTestId("onboarding-step-1");
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    await screen.findByTestId("onboarding-step-2");

    fireEvent.click(screen.getByTestId("onboarding-preset-anthropic"));
    expect(screen.getByTestId("onboarding-base-url")).toHaveValue(ANTHROPIC_BASE_URL);
    expect(screen.getByTestId("onboarding-model-id")).toHaveValue("claude-sonnet-4-20250514");

    fireEvent.click(screen.getByTestId("onboarding-preset-gemini"));
    expect(screen.getByTestId("onboarding-base-url")).toHaveValue(GEMINI_BASE_URL);
    expect(screen.getByTestId("onboarding-model-id")).toHaveValue("gemini-2.5-flash");

    // Fill API key and click Next directly without clicking Save & Test
    fireEvent.change(screen.getByTestId("onboarding-api-key"), {
      target: { value: "AIza-auto-save-key" },
    });
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));

    expect(await screen.findByTestId("onboarding-step-3")).toBeInTheDocument();
    expect(upsertedKinds).toEqual(["gemini"]);
    expect(fetchedProviderIds).toEqual(["prov-gem-auto"]);
    expect(settings.roles.main).toEqual({
      providerId: "prov-gem-auto",
      model: "gemini-2.5-flash",
    });
  });

  it("surfaces a non-blocking 1-click offline AI model download card for Lite builds with live progress and retry", async () => {
    const settings: AppSettings = {
      uiLang: "en-US",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    let modelsReady = false;
    let downloadAttempts = 0;
    let resolveSecondAttempt: (() => void) | null = null;
    let emitProgress: ((ev: { id: number; stage: string; done: number; total: number }) => void) | null = null;

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "providers_list") return [];
      if (cmd === "sidecar_ping") {
        return {
          version: "0.1.0",
          python: "3.12.14",
          modelsDir: "C:\\knowstar\\models",
          bgeM3Ready: modelsReady,
          rapidocrReady: false,
        };
      }
      if (cmd === "sidecar_download_models") {
        downloadAttempts += 1;
        const onEvent = (args as { onEvent?: { onmessage?: (ev: { id: number; stage: string; done: number; total: number }) => void } }).onEvent;
        if (downloadAttempts === 1) {
          throw { code: "network", message: "Mirror connection reset" };
        }
        return new Promise((resolve) => {
          emitProgress = (ev) => onEvent?.onmessage?.(ev);
          resolveSecondAttempt = () => {
            modelsReady = true;
            resolve({
              modelsDir: "C:\\knowstar\\models",
              only: "all",
              bgeM3Ready: true,
              rapidocrReady: false,
              files: ["bge-m3/model_int8.onnx"],
            });
          };
        });
      }
      return undefined;
    });

    renderWithProviders(<OnboardingModal isOpen onClose={vi.fn()} />);

    // Lite build card appears immediately on Step 1 without blocking Next/Skip
    const modelsCard = await screen.findByTestId("onboarding-models-card");
    expect(modelsCard).toHaveTextContent("Download Offline AI Models (~580 MB)");
    expect(screen.getByTestId("onboarding-next-btn")).not.toBeDisabled();
    expect(screen.getByTestId("onboarding-skip-btn")).not.toBeDisabled();

    // First click fails -> shows error alert with explicit Retry button
    fireEvent.click(screen.getByTestId("onboarding-download-models-btn"));
    expect(await screen.findByTestId("onboarding-models-error")).toHaveTextContent(
      "Mirror connection reset",
    );

    // Retry -> shows live progress bar updating to 55% -> completes to Ready
    fireEvent.click(screen.getByTestId("onboarding-models-retry-btn"));
    const progressBar = await screen.findByTestId("onboarding-models-progress-bar");
    expect(progressBar).toHaveAttribute("aria-valuenow", "0");

    await waitFor(() => expect(emitProgress).not.toBeNull());
    act(() => {
      emitProgress?.({ id: 1, stage: "download_models", done: 55, total: 100 });
    });
    expect(screen.getByTestId("onboarding-models-progress-bar")).toHaveAttribute(
      "aria-valuenow",
      "55",
    );

    await act(async () => {
      resolveSecondAttempt?.();
    });
    expect(await screen.findByTestId("onboarding-models-ready")).toBeInTheDocument();
    expect(screen.getByText("Unavailable")).toBeInTheDocument();
    expect(downloadAttempts).toBe(2);
  });

  it.each(["save", "next"])("binds the keyless local preset on %s", async (action) => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: false,
    };
    let upsertedInput: Record<string, unknown> | null = null;

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "providers_list") return [];
      if (cmd === "provider_upsert") {
        const input = (args as { input: Record<string, unknown> }).input;
        upsertedInput = input;
        return {
          id: "prov-local-1",
          name: String(input.name),
          kind: "local",
          baseUrl: String(input.baseUrl),
          hasKey: false,
          models: [],
        } satisfies ProviderView;
      }
      if (cmd === "provider_fetch_models") {
        return [
          {
            id: "llama3.3:latest",
            caps: { vision: false, json: true, tools: true, reasoning: false, contextWindow: 128_000 },
          },
        ];
      }
      if (cmd === "provider_test") {
        return { latencyMs: 6, modelCount: 1 };
      }
      return undefined;
    });

    renderWithProviders(<OnboardingModal isOpen onClose={vi.fn()} />);

    await screen.findByTestId("onboarding-step-1");
    fireEvent.click(screen.getByTestId("onboarding-next-btn"));
    await screen.findByTestId("onboarding-step-2");

    fireEvent.click(screen.getByTestId("onboarding-preset-local"));
    expect(screen.getByTestId("onboarding-provider-name")).toHaveValue("Ollama");
    expect(screen.getByTestId("onboarding-base-url")).toHaveValue(OLLAMA_BASE_URL);

    fireEvent.click(screen.getByTestId(action === "save" ? "onboarding-test-save-btn" : "onboarding-next-btn"));
    await screen.findByTestId(action === "save" ? "onboarding-test-success" : "onboarding-step-3");
    expect(upsertedInput).toMatchObject({
      name: "Ollama",
      kind: "local",
      baseUrl: OLLAMA_BASE_URL,
    });
    expect(upsertedInput).not.toHaveProperty("apiKey");
    expect(settings.roles.main).toEqual({
      providerId: "prov-local-1",
      model: "llama3.3:latest",
    });
  });
});
