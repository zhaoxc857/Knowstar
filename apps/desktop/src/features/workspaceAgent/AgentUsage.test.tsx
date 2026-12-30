import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import i18n from "@/i18n";
import type { AgentRun } from "@/lib/workspaceAgentIpc";
import { AgentUsage, estimateText } from "./AgentUsage";

afterEach(cleanup);

function usage(fields: Partial<AgentRun>) {
  const run = { model: "fixture", maxTokens: 8192, ...fields } as AgentRun;
  render(<AgentUsage run={run} />);
  return screen.getByTestId("agent-usage");
}

describe("workspace agent billing disclosures", () => {
  it.each(["mock", "local"] as const)("labels %s without implying a zero provider bill", (mode) => {
    const card = usage({mode, costCny: 0, estimatedCostCny: 0});
    expect(card).toHaveTextContent(i18n.t("workspaceUsage." + mode));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.unreported"));
    expect(card).not.toHaveTextContent("¥");
  });

  it("keeps provider counts separate from both monetary estimates and the ceiling", () => {
    const card = usage({
      mode: "provider", usageSource: "reported", promptTokens: 112, completionTokens: 38, tokens: 150,
      estimatedInputTokens: 97, estimatedCostCny: 0.5, costCny: 0.0000002, maxCostCny: 1, attemptNumber: 2,
    });
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.reported", {input:112, output:38, total:150}));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.input", {tokens:97}));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.cap", {amount:"¥1"}));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.upper", {amount:"¥0.5"}));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.attempt", {num:2}));
    expect(card).toHaveTextContent("< ¥0.000001");
  });

  it("does not label fallback counts as reported or infer subscription costs", () => {
    const card = usage({mode:"subscription", usageSource:"estimated", promptTokens:100, completionTokens:1, tokens:101});
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.estimated", {input:100, output:1, total:101}));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.subscription"));
    expect(card).not.toHaveTextContent("¥");
  });

  it("leaves unavailable prices unknown before and after dispatch", () => {
    expect(estimateText({mode:"provider", estimatedCostCny:null}, i18n.t)).toBe(i18n.t("workspaceControl.unknown"));
    const card = usage({mode:"provider", tokens:0, costCny:null});
    expect(card).toHaveTextContent(i18n.t("workspaceControl.unknown"));
    expect(card).toHaveTextContent(i18n.t("workspaceUsage.pending"));
    expect(card).not.toHaveTextContent("¥");
  });
});
