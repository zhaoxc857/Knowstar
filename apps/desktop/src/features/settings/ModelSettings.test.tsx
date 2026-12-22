import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import {
  ANTHROPIC_BASE_URL,
  api,
  DEEPSEEK_BASE_URL,
  GEMINI_BASE_URL,
  LLAMA_CPP_BASE_URL,
  LM_STUDIO_BASE_URL,
  OLLAMA_BASE_URL,
  VLLM_BASE_URL,
  type AppSettings,
  type ProviderView,
} from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { ModelSettings } from "./ModelSettings";

const DEFAULT_SETTINGS: AppSettings = {
  uiLang: "zh-CN",
  outputLang: null,
  theme: "system",
  roles: {},
};

describe("ModelSettings", () => {
  afterEach(async () => {
    cleanup();
    vi.restoreAllMocks();
    await i18n.changeLanguage("zh-CN");
  });

  it("preserves DeepSeek default and switches presets for Anthropic, Gemini, and OpenAI-compatible", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([]);
    vi.spyOn(api, "settingsGet").mockResolvedValue(DEFAULT_SETTINGS);

    renderWithProviders(<ModelSettings />);

    fireEvent.click(await screen.findByRole("button", { name: "添加服务商" }));

    const kindSelect = screen.getByLabelText("类型") as HTMLSelectElement;
    const nameInput = screen.getByLabelText("名称") as HTMLInputElement;
    const urlInput = screen.getByLabelText("API 地址") as HTMLInputElement;

    expect(kindSelect.value).toBe("deepseek");
    expect(nameInput.value).toBe("DeepSeek");
    expect(urlInput.value).toBe(DEEPSEEK_BASE_URL);

    fireEvent.change(kindSelect, { target: { value: "anthropic" } });
    expect(nameInput.value).toBe("Anthropic");
    expect(urlInput.value).toBe(ANTHROPIC_BASE_URL);

    fireEvent.change(kindSelect, { target: { value: "gemini" } });
    expect(nameInput.value).toBe("Gemini");
    expect(urlInput.value).toBe(GEMINI_BASE_URL);

    fireEvent.change(kindSelect, { target: { value: "local" } });
    expect(nameInput.value).toBe("Ollama");
    expect(urlInput.value).toBe(OLLAMA_BASE_URL);

    fireEvent.click(screen.getByTestId("local-preset-lmstudio"));
    expect(nameInput.value).toBe("LM Studio");
    expect(urlInput.value).toBe(LM_STUDIO_BASE_URL);

    fireEvent.click(screen.getByTestId("local-preset-vllm"));
    expect(nameInput.value).toBe("vLLM");
    expect(urlInput.value).toBe(VLLM_BASE_URL);

    fireEvent.click(screen.getByTestId("local-preset-llamacpp"));
    expect(nameInput.value).toBe("llama.cpp");
    expect(urlInput.value).toBe(LLAMA_CPP_BASE_URL);

    fireEvent.change(kindSelect, { target: { value: "openai_compatible" } });
    expect(nameInput.value).toBe("");
    expect(urlInput.value).toBe("");
  });

  it("creates keyless local Ollama provider, auto-fetches local models without API key, and supports manual model ID entry", async () => {
    const localProvider: ProviderView = {
      id: "p-local-ollama",
      name: "Ollama",
      kind: "local",
      baseUrl: OLLAMA_BASE_URL,
      hasKey: false,
      models: [
        {
          id: "qwen2.5:14b",
          caps: { vision: false, json: true, tools: true, reasoning: false, contextWindow: 128_000 },
        },
      ],
    };

    vi.spyOn(api, "providersList").mockResolvedValueOnce([]).mockResolvedValue([localProvider]);
    vi.spyOn(api, "settingsGet").mockResolvedValue(DEFAULT_SETTINGS);
    const upsertSpy = vi.spyOn(api, "providerUpsert").mockResolvedValue({
      ...localProvider,
      models: [],
    });
    const fetchSpy = vi.spyOn(api, "providerFetchModels").mockResolvedValue(localProvider.models);
    const setCapsSpy = vi.spyOn(api, "providerSetModelCaps").mockResolvedValue();

    renderWithProviders(<ModelSettings />);

    fireEvent.click(await screen.findByRole("button", { name: "添加服务商" }));
    fireEvent.change(screen.getByLabelText("类型"), { target: { value: "local" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(upsertSpy).toHaveBeenCalledWith({
        name: "Ollama",
        kind: "local",
        baseUrl: OLLAMA_BASE_URL,
        apiKey: undefined,
      }),
    );
    await waitFor(() => expect(fetchSpy).toHaveBeenCalledWith("p-local-ollama"));
    expect(await screen.findByTestId("provider-keyless-badge-p-local-ollama")).toHaveTextContent("本地免密");

    const manualInput = screen.getByTestId("manual-model-input-p-local-ollama");
    fireEvent.change(manualInput, { target: { value: "deepseek-r1:14b" } });
    fireEvent.click(screen.getByTestId("manual-model-add-p-local-ollama"));

    await waitFor(() =>
      expect(setCapsSpy).toHaveBeenCalledWith("p-local-ollama", "deepseek-r1:14b", {
        vision: false,
        json: true,
        tools: true,
        reasoning: true,
      }),
    );
  });

  it("creates Anthropic provider, auto-fetches models, and renders context window badges", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-ant",
        name: "Anthropic",
        kind: "anthropic",
        baseUrl: ANTHROPIC_BASE_URL,
        hasKey: true,
        models: [
          {
            id: "claude-sonnet-4-20250514",
            caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
          },
        ],
      },
      {
        id: "p-gem",
        name: "Gemini",
        kind: "gemini",
        baseUrl: GEMINI_BASE_URL,
        hasKey: true,
        models: [
          {
            id: "gemini-2.5-flash",
            caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 1_000_000 },
          },
        ],
      },
    ];

    const listSpy = vi.spyOn(api, "providersList").mockResolvedValueOnce([]).mockResolvedValue(providers);
    vi.spyOn(api, "settingsGet").mockResolvedValue(DEFAULT_SETTINGS);
    const upsertSpy = vi.spyOn(api, "providerUpsert").mockResolvedValue({
      id: "p-ant",
      name: "Anthropic",
      kind: "anthropic",
      baseUrl: ANTHROPIC_BASE_URL,
      hasKey: true,
      models: [],
    });
    const fetchSpy = vi.spyOn(api, "providerFetchModels").mockResolvedValue(providers[0].models);

    renderWithProviders(<ModelSettings />);

    fireEvent.click(await screen.findByRole("button", { name: "添加服务商" }));
    fireEvent.change(screen.getByLabelText("类型"), { target: { value: "anthropic" } });
    fireEvent.change(screen.getByLabelText("API Key"), { target: { value: "sk-ant-test" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(upsertSpy).toHaveBeenCalledWith({
        name: "Anthropic",
        kind: "anthropic",
        baseUrl: ANTHROPIC_BASE_URL,
        apiKey: "sk-ant-test",
      }),
    );
    await waitFor(() => expect(fetchSpy).toHaveBeenCalledWith("p-ant"));
    await waitFor(() => expect(listSpy).toHaveBeenCalledTimes(2));

    expect((await screen.findAllByText("claude-sonnet-4-20250514")).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("200K")).toBeInTheDocument();
    expect(screen.getAllByText("gemini-2.5-flash").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("1M")).toBeInTheDocument();
  });

  it("toggles model caps preserving contextWindow, assigns roles, and invalidates settings on delete", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-ant",
        name: "Anthropic",
        kind: "anthropic",
        baseUrl: ANTHROPIC_BASE_URL,
        hasKey: true,
        models: [
          {
            id: "claude-sonnet-4-20250514",
            caps: { vision: true, json: true, tools: true, reasoning: true, contextWindow: 200_000 },
          },
        ],
      },
    ];
    let currentSettings: AppSettings = {
      ...DEFAULT_SETTINGS,
      roles: {
        main: { providerId: "p-ant", model: "claude-sonnet-4-20250514" },
      },
    };

    const listSpy = vi.spyOn(api, "providersList").mockResolvedValue(providers);
    const settingsGetSpy = vi.spyOn(api, "settingsGet").mockImplementation(async () => currentSettings);
    const settingsSetSpy = vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
      currentSettings = next;
    });
    const setCapsSpy = vi.spyOn(api, "providerSetModelCaps").mockResolvedValue();
    const deleteSpy = vi.spyOn(api, "providerDelete").mockResolvedValue();

    renderWithProviders(<ModelSettings />);

    const visionBox = await screen.findByRole("checkbox", { name: "claude-sonnet-4-20250514 vision" });
    fireEvent.click(visionBox);

    await waitFor(() =>
      expect(setCapsSpy).toHaveBeenCalledWith("p-ant", "claude-sonnet-4-20250514", {
        vision: false,
        json: true,
        tools: true,
        reasoning: true,
        contextWindow: 200_000,
      }),
    );

    const visionRole = screen.getByLabelText("识图模型");
    fireEvent.change(visionRole, { target: { value: "p-ant::claude-sonnet-4-20250514" } });
    await waitFor(() =>
      expect(settingsSetSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          roles: expect.objectContaining({
            vision: { providerId: "p-ant", model: "claude-sonnet-4-20250514" },
          }),
        }),
      ),
    );

    const callsBeforeDelete = settingsGetSpy.mock.calls.length;
    fireEvent.click(screen.getByTitle("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(deleteSpy).toHaveBeenCalledWith("p-ant"));
    await waitFor(() => expect(settingsGetSpy.mock.calls.length).toBeGreaterThan(callsBeforeDelete));
    expect(listSpy.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it("preserves both role assignments when main and reasoner roles are changed back-to-back", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-mock",
        name: "MockOpenAI",
        kind: "openai_compatible",
        baseUrl: "http://127.0.0.1:9999/v1",
        hasKey: true,
        models: [
          { id: "mock-main", caps: { vision: false, json: true, tools: false, reasoning: false } },
          { id: "mock-reasoner", caps: { vision: false, json: true, tools: false, reasoning: true } },
        ],
      },
    ];
    let currentSettings: AppSettings = { ...DEFAULT_SETTINGS, roles: {} };
    vi.spyOn(api, "providersList").mockResolvedValue(providers);
    vi.spyOn(api, "settingsGet").mockImplementation(async () => currentSettings);
    const settingsSetSpy = vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
      await new Promise((r) => setTimeout(r, 15));
      currentSettings = next;
    });

    renderWithProviders(<ModelSettings />);

    const mainSel = (await screen.findByLabelText("主模型")) as HTMLSelectElement;
    const reasonerSel = screen.getByLabelText("推理模型") as HTMLSelectElement;

    fireEvent.change(mainSel, { target: { value: "p-mock::mock-main" } });
    fireEvent.change(reasonerSel, { target: { value: "p-mock::mock-reasoner" } });

    await waitFor(() =>
      expect(currentSettings.roles).toEqual({
        main: { providerId: "p-mock", model: "mock-main" },
        reasoner: { providerId: "p-mock", model: "mock-reasoner" },
      }),
    );
    expect(settingsSetSpy).toHaveBeenCalledTimes(2);
  });

  it("renders fast model role card, assigns model, and persists via settingsSet", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-gem",
        name: "Gemini",
        kind: "gemini",
        baseUrl: GEMINI_BASE_URL,
        hasKey: true,
        models: [
          {
            id: "gemini-2.5-flash",
            caps: { vision: true, json: true, tools: true, reasoning: false, contextWindow: 1_000_000 },
          },
        ],
      },
    ];
    let currentSettings: AppSettings = {
      ...DEFAULT_SETTINGS,
      roles: {
        main: { providerId: "p-gem", model: "gemini-2.5-flash" },
      },
    };

    vi.spyOn(api, "providersList").mockResolvedValue(providers);
    vi.spyOn(api, "settingsGet").mockImplementation(async () => currentSettings);
    const settingsSetSpy = vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
      currentSettings = next;
    });

    renderWithProviders(<ModelSettings />);

    const fastSelect = (await screen.findByLabelText("快速模型")) as HTMLSelectElement;
    expect(fastSelect.id).toBe("role-fast");
    expect(fastSelect.value).toBe("");
    expect(screen.getByText("快速摘要、文献初筛与轻量提取等任务（可选）")).toBeInTheDocument();
    expect(screen.queryByText("settings.models.role.fast")).toBeNull();

    fireEvent.change(fastSelect, { target: { value: "p-gem::gemini-2.5-flash" } });

    await waitFor(() =>
      expect(settingsSetSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          roles: expect.objectContaining({
            main: { providerId: "p-gem", model: "gemini-2.5-flash" },
            fast: { providerId: "p-gem", model: "gemini-2.5-flash" },
          }),
        }),
      ),
    );
    await waitFor(() => expect(fastSelect.value).toBe("p-gem::gemini-2.5-flash"));

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(await screen.findByLabelText("Fast model")).toBe(fastSelect);
    expect(
      screen.getByText("Quick summaries, screening, and lightweight extraction (optional)"),
    ).toBeInTheDocument();
  });

  it("renders fallback option for bound models missing from provider.models, prevents concurrent cap checkbox overwrites, and surfaces query errors", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: DEEPSEEK_BASE_URL,
        hasKey: true,
        models: [
          {
            id: "deepseek-chat",
            caps: { vision: false, json: true, tools: false, reasoning: false },
          },
        ],
      },
    ];
    const currentSettings: AppSettings = {
      ...DEFAULT_SETTINGS,
      roles: {
        main: { providerId: "p-ds", model: "deepseek-reasoner-custom" },
      },
    };

    vi.spyOn(api, "providersList").mockResolvedValue(providers);
    vi.spyOn(api, "settingsGet").mockResolvedValue(currentSettings);
    const setCapsSpy = vi
      .spyOn(api, "providerSetModelCaps")
      .mockImplementation(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });

    const { unmount } = renderWithProviders(<ModelSettings />);

    // Role select echoes bound model even though deepseek-reasoner-custom is not in p-ds.models
    const mainSelect = (await screen.findByLabelText("主模型")) as HTMLSelectElement;
    expect(mainSelect.value).toBe("p-ds::deepseek-reasoner-custom");

    // Back-to-back clicks on vision and tools checkboxes must preserve both changes
    const visionBox = await screen.findByRole("checkbox", { name: "deepseek-chat vision" });
    const toolsBox = screen.getByRole("checkbox", { name: "deepseek-chat tools" });
    fireEvent.click(visionBox);
    fireEvent.click(toolsBox);

    await waitFor(() => expect(setCapsSpy).toHaveBeenCalledTimes(2));
    expect(setCapsSpy).toHaveBeenNthCalledWith(2, "p-ds", "deepseek-chat", {
      vision: true,
      json: true,
      tools: true,
      reasoning: false,
    });
    unmount();

    vi.restoreAllMocks();
    vi.spyOn(api, "providersList").mockRejectedValue({
      code: "db",
      message: "providers table locked",
    });
    vi.spyOn(api, "settingsGet").mockResolvedValue(DEFAULT_SETTINGS);

    renderWithProviders(<ModelSettings />);
    expect(await screen.findByTestId("model-settings-error")).toHaveTextContent(
      "providers table locked",
    );
  });

  it("persists role fallbacks, monthly budget cap, hard stop toggle, and renders ONNX acceleration status", async () => {
    const providers: ProviderView[] = [
      {
        id: "p-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: DEEPSEEK_BASE_URL,
        hasKey: true,
        models: [
          { id: "deepseek-chat", caps: { vision: false, json: true, tools: true, reasoning: false } },
        ],
      },
      {
        id: "p-ant",
        name: "Anthropic",
        kind: "anthropic",
        baseUrl: ANTHROPIC_BASE_URL,
        hasKey: true,
        models: [
          { id: "claude-sonnet-4-20250514", caps: { vision: true, json: true, tools: true, reasoning: true } },
        ],
      },
    ];
    let currentSettings: AppSettings = {
      ...DEFAULT_SETTINGS,
      roles: {
        main: { providerId: "p-ds", model: "deepseek-chat" },
      },
    };

    vi.spyOn(api, "providersList").mockResolvedValue(providers);
    vi.spyOn(api, "settingsGet").mockImplementation(async () => currentSettings);
    const settingsSetSpy = vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
      currentSettings = next;
    });
    vi.spyOn(api, "sidecarPing").mockResolvedValue({
      version: "0.1.0",
      python: "3.12.14",
      executionProvider: "DmlExecutionProvider",
      rerankerReady: true,
    });

    renderWithProviders(<ModelSettings />);

    // 1. Hardware acceleration & reranker status displayed
    await waitFor(() =>
      expect(screen.getByTestId("sidecar-execution-provider")).toHaveTextContent(
        "DmlExecutionProvider",
      ),
    );
    expect(screen.getByTestId("sidecar-reranker-status")).toHaveTextContent("模型已就绪");

    // 2. Configure backup failover model for main role
    const mainFallbackSel = (await screen.findByLabelText("主模型备用模型")) as HTMLSelectElement;
    fireEvent.change(mainFallbackSel, { target: { value: "p-ant::claude-sonnet-4-20250514" } });
    await waitFor(() =>
      expect(settingsSetSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          roleFallbacks: expect.objectContaining({
            main: { providerId: "p-ant", model: "claude-sonnet-4-20250514" },
          }),
        }),
      ),
    );

    // 3. Configure monthly budget cap and toggle hard stop
    const budgetInput = screen.getByLabelText("月度预算上限（CNY）") as HTMLInputElement;
    fireEvent.change(budgetInput, { target: { value: "88.5" } });
    fireEvent.click(screen.getByRole("button", { name: "保存预算" }));
    await waitFor(() =>
      expect(currentSettings.monthlyBudgetCny).toBe(88.5),
    );

    const hardStopBox = screen.getByLabelText("超出预算时硬性停止新的 LLM 请求") as HTMLInputElement;
    fireEvent.click(hardStopBox);
    await waitFor(() => expect(currentSettings.budgetHardStop).toBe(true));
  });
});
