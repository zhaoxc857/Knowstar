import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { AgentEstimate, AgentRun } from "@/lib/workspaceAgentIpc";

function cny(amount: number) {
  return amount > 0 && amount < 0.000001 ? "< ¥0.000001" : "¥" + Number(amount.toFixed(6));
}

export function estimateText(estimate: Pick<AgentEstimate, "mode" | "estimatedCostCny">, t: TFunction) {
  const price = estimate.estimatedCostCny;
  const description = estimate.mode === "mock" || estimate.mode === "local" || estimate.mode === "subscription"
    ? t("workspaceUsage." + estimate.mode)
    : price && price > 0 ? t("workspaceUsage.upper", { amount: cny(price) }) : t("workspaceControl.unknown");
  return description;
}

export function AgentUsage({run}: {run: AgentRun}) {
  const {t} = useTranslation();
  const reported = run.usageSource === "reported";
  const counted = run.promptTokens != null && run.completionTokens != null;
  const cost = run.costCny != null && run.costCny > 0 ? cny(run.costCny) : null;
  const limit = run.maxCostCny == null ? null : cny(run.maxCostCny);
  return <div className="space-y-1 text-xs text-muted-foreground tabular-nums [overflow-wrap:anywhere]" data-testid="agent-usage">
    <p>{run.model} · {t("workspaceUsage.limit", {tokens:run.maxTokens})}
      {limit && " · " + t("workspaceUsage.cap", {amount:limit})}
      {!!run.attemptNumber && run.attemptNumber > 1 && " · " + t("workspaceUsage.attempt",{num:run.attemptNumber})}</p>
    <p>{estimateText({ mode: run.mode ?? "provider", estimatedCostCny: run.estimatedCostCny ?? null },t)}</p>
    {run.estimatedInputTokens != null && <p>{t("workspaceUsage.input", {tokens:run.estimatedInputTokens})}</p>}
    <p>{counted ? t(reported ? "workspaceUsage.reported" : "workspaceUsage.estimated", {
      input:run.promptTokens,output:run.completionTokens,total:run.tokens,
    }) : run.tokens != null && run.tokens > 0 ? t("workspaceUsage.legacy",{tokens:run.tokens})
      : t(run.mode === "local" || run.mode === "mock" ? "workspaceUsage.unreported" : "workspaceUsage.pending")}</p>
    {cost && <p>{t("workspaceUsage.amount", { amount:cost })}</p>}
  </div>;
}
