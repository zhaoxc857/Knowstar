import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { ModelQuotaCard } from "./ModelQuotaCard";

describe("ModelQuotaCard", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("links to the current ChatGPT plan even when a DeepSeek provider is available", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([
      { id: "api", name: "DeepSeek", kind: "deepseek", baseUrl: "https://api.deepseek.com", hasKey: true, models: [] },
      { id: "plan", name: "ChatGPT", kind: "chatgpt", baseUrl: "https://api.openai.com/v1", hasKey: true, models: [] },
    ]);
    const balance = vi.spyOn(api, "providerBalance");
    const manage = vi.spyOn(api, "chatgptManageUsage").mockResolvedValue();
    renderWithProviders(<ModelQuotaCard mainProviderId="plan" />);
    fireEvent.click(await screen.findByRole("button", { name: "管理用量" }));
    expect(manage).toHaveBeenCalledOnce();
    expect(balance).not.toHaveBeenCalled();
  });

  it("displays DeepSeek official balance and local token usage stats", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([
      {
        id: "prov-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [],
      },
    ]);
    const balanceSpy = vi.spyOn(api, "providerBalance").mockResolvedValue({
      isAvailable: true,
      balanceInfos: [
        {
          currency: "CNY",
          totalBalance: "110.00",
          grantedBalance: "10.00",
          toppedUpBalance: "100.00",
        },
      ],
    });
    const usageSpy = vi.spyOn(api, "usageSummary").mockResolvedValue({
      totalRequests: 84,
      totalPromptTokens: 38_952,
      totalCompletionTokens: 73_795,
      todayRequests: 12,
      todayPromptTokens: 5_000,
      todayCompletionTokens: 7_500,
      todayCostCny: 0.62,
      totalCostCny: 1.45,
      byProvider: [],
    });

    renderWithProviders(<ModelQuotaCard />);

    const card = await screen.findByTestId("model-quota-card");
    await waitFor(() => expect(card).toHaveTextContent("¥110.00"));
    expect(card).toHaveTextContent("充值 100.00");
    expect(card).toHaveTextContent("赠送 10.00");
    expect(card).toHaveTextContent("12.5K");
    expect(screen.getByTestId("quota-today-cost")).toHaveTextContent("≈ ¥0.62");
    expect(card).toHaveTextContent("112.7K");
    expect(card).toHaveTextContent("84 次");
    expect(screen.getByTestId("quota-token-split-bar")).toBeInTheDocument();
    expect(screen.getByTestId("quota-prompt-segment")).toHaveStyle({ width: "35%" });
    expect(screen.getByTestId("quota-completion-segment")).toHaveStyle({ width: "65%" });

    fireEvent.click(screen.getByRole("button", { name: "刷新额度" }));
    await waitFor(() => expect(balanceSpy).toHaveBeenCalledTimes(2));
    expect(usageSpy).toHaveBeenCalledTimes(2);
  });

  it("shows configure DeepSeek prompt when no DeepSeek key is set", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([]);
    vi.spyOn(api, "usageSummary").mockResolvedValue({
      totalRequests: 0,
      totalPromptTokens: 0,
      totalCompletionTokens: 0,
      todayRequests: 0,
      todayPromptTokens: 0,
      todayCompletionTokens: 0,
      todayCostCny: 0,
      totalCostCny: 0,
      byProvider: [],
    });

    renderWithProviders(<ModelQuotaCard />);
    expect(await screen.findByRole("link", { name: "配置 DeepSeek 查看余额" })).toBeInTheDocument();
    expect(screen.queryByTestId("quota-token-split-bar")).not.toBeInTheDocument();
  });

  it("shows non-DeepSeek balance notice when only Anthropic or Gemini provider has a key", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([
      {
        id: "prov-ant",
        name: "Anthropic",
        kind: "anthropic",
        baseUrl: "https://api.anthropic.com",
        hasKey: true,
        models: [],
      },
    ]);
    const balanceSpy = vi.spyOn(api, "providerBalance");
    vi.spyOn(api, "usageSummary").mockResolvedValue({
      totalRequests: 3,
      totalPromptTokens: 1_200,
      totalCompletionTokens: 800,
      todayRequests: 3,
      todayPromptTokens: 1_200,
      todayCompletionTokens: 800,
      todayCostCny: 0,
      totalCostCny: 0,
      byProvider: [],
    });

    renderWithProviders(<ModelQuotaCard />);

    const card = await screen.findByTestId("model-quota-card");
    expect(
      await screen.findByText("当前服务商不支持余额查询（仅 DeepSeek 支持）"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "配置 DeepSeek 查看余额" })).not.toBeInTheDocument();
    expect(balanceSpy).not.toHaveBeenCalled();
    expect(card).toHaveTextContent("2.0K");
    expect(screen.getByTestId("quota-today-cost")).toHaveTextContent("—");
  });

  it("does not query DeepSeek balance for openai_compatible proxy URLs containing 'deepseek'", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([
      {
        id: "prov-proxy",
        name: "OpenRouter Proxy",
        kind: "openai_compatible",
        baseUrl: "https://proxy.example.com/deepseek/v1",
        hasKey: true,
        models: [],
      },
    ]);
    const balanceSpy = vi.spyOn(api, "providerBalance");
    vi.spyOn(api, "usageSummary").mockResolvedValue({
      totalRequests: 1,
      totalPromptTokens: 500,
      totalCompletionTokens: 500,
      todayRequests: 1,
      todayPromptTokens: 500,
      todayCompletionTokens: 500,
      todayCostCny: 0,
      totalCostCny: 0,
      byProvider: [],
    });

    renderWithProviders(<ModelQuotaCard />);
    await screen.findByText("当前服务商不支持余额查询（仅 DeepSeek 支持）");
    expect(balanceSpy).not.toHaveBeenCalled();
  });

  it("renders compact sidebar mode with today's estimated cost pill", async () => {
    vi.spyOn(api, "providersList").mockResolvedValue([
      {
        id: "prov-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [],
      },
    ]);
    vi.spyOn(api, "providerBalance").mockResolvedValue({
      isAvailable: true,
      balanceInfos: [],
    });
    vi.spyOn(api, "usageSummary").mockResolvedValue({
      totalRequests: 5,
      totalPromptTokens: 2_000,
      totalCompletionTokens: 3_000,
      todayRequests: 5,
      todayPromptTokens: 2_000,
      todayCompletionTokens: 3_000,
      todayCostCny: 0.18,
      totalCostCny: 0.18,
      byProvider: [],
    });

    renderWithProviders(<ModelQuotaCard compact />);
    expect(await screen.findByTestId("model-quota-card")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByTestId("quota-today-cost")).toHaveTextContent("≈ ¥0.18"),
    );
  });
});
