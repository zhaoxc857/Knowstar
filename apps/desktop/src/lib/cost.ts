import type { CostEstimate, UsageSummary } from "@/lib/ipc";

export function formatCny(amount: number): string {
  if (!Number.isFinite(amount) || amount < 0) return "—";
  if (amount > 0 && amount < 0.01) return "< ¥0.01";
  return `¥${amount.toFixed(2)}`;
}

// A zero quote can mean that the provider has no local price.
export function estimatedPrice(estimate: CostEstimate | undefined): string | null {
  if (!estimate?.isDeepseekPricing || estimate.currency !== "CNY") return null;
  const amount = estimate.estimatedCostCny;
  return Number.isFinite(amount) && amount > 0 ? formatCny(amount) : null;
}

export function todayPrice(usage: UsageSummary | null | undefined): string {
  if (!usage || !Number.isFinite(usage.todayCostCny)) return "—";
  if (usage.todayCostCny <= 0) return usage.todayRequests ? "—" : formatCny(0);
  return usage.todayCostCny < 0.01 ? formatCny(usage.todayCostCny) : `≈ ${formatCny(usage.todayCostCny)}`;
}
