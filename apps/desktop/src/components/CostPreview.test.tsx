import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type CostEstimate } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { CostPreview } from "./CostPreview";

const request = { scopeKind: "course", scopeId: "course-a", skillId: "ks.learn.lecture-notes" };
const estimate: CostEstimate = {
  promptTokens: 2500, completionTokens: 1600, estimatedCostCny: 0.008, currency: "CNY",
  roleUsed: "main", modelUsed: "model-private", stepCount: 5, isDeepseekPricing: true,
};

describe("CostPreview", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("shows a sub-cent amount without rounding it down to zero or revealing the breakdown", async () => {
    vi.spyOn(api, "skillEstimateCost").mockResolvedValue(estimate);
    renderWithProviders(<CostPreview request={request} testId="price" />);
    expect(await screen.findByText("预估费用 < ¥0.01")).toBeVisible();
    const preview = screen.getByTestId("price");
    expect(preview).not.toHaveTextContent(/0\.00|2500|1600|模型|步骤|tokens|model-private/i);
    expect(preview.querySelector("[title], details")).toBeNull();
  });

  it.each([
    { isDeepseekPricing: false },
    { estimatedCostCny: 0 },
    { estimatedCostCny: NaN },
    { currency: "USD" },
  ])("shows a concise warning for an unavailable quote %j", async (overrides) => {
    vi.spyOn(api, "skillEstimateCost").mockResolvedValue({ ...estimate, ...overrides });
    renderWithProviders(<CostPreview request={request} testId="price" />);
    expect(await screen.findByText("暂无法估价，可能产生费用")).toBeVisible();
    expect(screen.getByTestId("price")).not.toHaveTextContent(/¥|model-private|tokens/i);
  });

  it("does not show provider diagnostics when estimation fails", async () => {
    vi.spyOn(api, "skillEstimateCost").mockRejectedValue(new Error("model-private 2500 tokens"));
    renderWithProviders(<CostPreview request={request} testId="price" />);
    expect(await screen.findByText("暂无法估价，可能产生费用")).toBeVisible();
    expect(screen.getByTestId("price")).not.toHaveTextContent(/2500|model-private|tokens/i);
  });

  it.each(["role_not_configured", "no_api_key"])("keeps the setup shortcut and closes the generator for %s", async (code) => {
    const onNavigateAway = vi.fn();
    vi.spyOn(api, "skillEstimateCost").mockRejectedValue({ code, message: "main" });
    renderWithProviders(<CostPreview request={request} testId="price" onNavigateAway={onNavigateAway} />);
    const link = await screen.findByRole("link", { name: "去配置模型" });
    expect(link).toHaveAttribute("href", "/settings?tab=models");
    fireEvent.click(link);
    expect(onNavigateAway).toHaveBeenCalledOnce();
  });
});
