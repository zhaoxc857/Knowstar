import { useQuery } from "@tanstack/react-query";
import { RefreshCw, Wallet } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { api, isProviderReady, type DeepSeekBalanceInfo } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { ChatGptUsage } from "./ChatGptUsage";

function startOfTodayMs(): number {
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
}

function formatCompactTokens(tokens: number): string {
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 1_000) return `${(tokens / 1_000).toFixed(1)}K`;
  return String(tokens);
}

function formatEstimatedCny(amount: number): string {
  if (amount <= 0) return "¥0.00";
  if (amount < 0.01) return `≈ ¥${amount.toFixed(4)}`;
  return `≈ ¥${amount.toFixed(2)}`;
}

function formatCurrencyAmount(info: DeepSeekBalanceInfo): string {
  const sym = info.currency === "CNY" ? "¥" : info.currency === "USD" ? "$" : `${info.currency} `;
  return `${sym}${info.totalBalance}`;
}

function pickPrimaryBalance(infos: DeepSeekBalanceInfo[]): DeepSeekBalanceInfo | null {
  if (!infos.length) return null;
  return infos.find((b) => b.currency === "CNY") ?? infos[0];
}

export function ModelQuotaCard({ compact = false, mainProviderId }: { compact?: boolean; mainProviderId?: string }) {
  const { t } = useTranslation();

  const providersQuery = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
    staleTime: 30_000,
    retry: false,
  });

  const plan = providersQuery.data?.find((p) => p.kind === "chatgpt" && p.id === mainProviderId);
  const deepseekProvider = plan
    ? undefined
    : providersQuery.data?.find((p) => p.kind === "deepseek" && p.hasKey);
  const hasAnyReadyProvider = (providersQuery.data ?? []).some((p) => isProviderReady(p));
  const nonDeepseekOnly = !deepseekProvider && hasAnyReadyProvider;

  const balanceQuery = useQuery({
    queryKey: ["providerBalance", deepseekProvider?.id],
    queryFn: async () => (await api.providerBalance(deepseekProvider!.id)) ?? null,
    enabled: Boolean(deepseekProvider?.id),
    staleTime: 60_000,
    retry: false,
  });

  const usageQuery = useQuery({
    queryKey: ["usageSummary"],
    queryFn: async () => (await api.usageSummary(startOfTodayMs())) ?? null,
    staleTime: 15_000,
    retry: false,
  });

  const primaryBalance = balanceQuery.data ? pickPrimaryBalance(balanceQuery.data.balanceInfos) : null;
  const usage = usageQuery.data;
  const todayTokens = usage ? usage.todayPromptTokens + usage.todayCompletionTokens : 0;
  const totalTokens = usage ? usage.totalPromptTokens + usage.totalCompletionTokens : 0;
  const promptPct =
    usage && totalTokens > 0
      ? Math.min(100, Math.max(0, Math.round((usage.totalPromptTokens / totalTokens) * 100)))
      : 0;
  const completionPct = totalTokens > 0 ? 100 - promptPct : 0;
  const todayCostCny = usage?.todayCostCny ?? 0;
  const totalCostCny = usage?.totalCostCny ?? 0;
  const isRefreshing = balanceQuery.isFetching || usageQuery.isFetching;

  const handleRefresh = () => {
    void usageQuery.refetch();
    if (deepseekProvider) {
      void balanceQuery.refetch();
    }
  };

  const formattedTodayCost =
    nonDeepseekOnly && todayCostCny === 0 && totalCostCny === 0
      ? "—"
      : formatEstimatedCny(todayCostCny);

  if (compact) {
    return (
      <div
        data-testid="model-quota-card"
        title={`${t("quota.title")} · ${t("quota.todayCost")}: ${formattedTodayCost}`}
        className="ks-glass-chrome mb-2 flex shrink-0 flex-col items-center gap-1 rounded-xl border border-border px-1.5 py-2 text-center"
      >
        <div className="flex size-5 items-center justify-center rounded-md bg-primary/14 text-primary">
          <Wallet className="size-3" />
        </div>
        <span
          data-testid="quota-today-cost"
          className="max-w-full truncate text-[10px] font-semibold tabular-nums text-purple-600 dark:text-purple-400"
        >
          {formattedTodayCost}
        </span>
      </div>
    );
  }

  return (
    <div
      data-testid="model-quota-card"
      className="ks-glass-chrome mb-3 shrink-0 rounded-2xl border border-border p-3 text-xs"
    >
      <div className="flex items-center justify-between gap-1.5">
        <div className="flex min-w-0 items-center gap-2 font-medium text-foreground">
          <div className="flex size-6 shrink-0 items-center justify-center rounded-lg bg-primary/14 text-primary">
            <Wallet className="size-3.5" />
          </div>
          <span className="truncate">{t("quota.title")}</span>
        </div>
        <button
          type="button"
          onClick={handleRefresh}
          disabled={isRefreshing}
          aria-label={t("quota.refresh")}
          title={t("quota.refresh")}
          className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-50"
        >
          <RefreshCw className={cn("size-3", isRefreshing && "animate-spin")} />
        </button>
      </div>

      <div className="mt-2">
        {plan ? (
          <ChatGptUsage provider={plan} />
        ) : deepseekProvider ? (
          balanceQuery.isLoading ? (
            <div className="text-[11px] text-muted-foreground">{t("common.loading")}</div>
          ) : balanceQuery.isError ? (
            <div className="text-[11px] text-amber-700 dark:text-amber-300">{t("quota.fetchError")}</div>
          ) : primaryBalance ? (
            <div className="space-y-0.5">
              <div className="flex items-center justify-between gap-1">
                <span className="text-[11px] text-muted-foreground">{t("quota.deepseekBalance")}</span>
                <span
                  className={cn(
                    "font-semibold tabular-nums",
                    balanceQuery.data?.isAvailable
                      ? "text-emerald-700 dark:text-emerald-400"
                      : "text-amber-700 dark:text-amber-300",
                  )}
                >
                  {formatCurrencyAmount(primaryBalance)}
                </span>
              </div>
              {(Number(primaryBalance.toppedUpBalance) > 0 || Number(primaryBalance.grantedBalance) > 0) && (
                <div className="flex items-center justify-between gap-1 text-[10px] text-muted-foreground tabular-nums">
                  <span>
                    {t("quota.toppedUp")} {primaryBalance.toppedUpBalance}
                  </span>
                  <span>
                    {t("quota.granted")} {primaryBalance.grantedBalance}
                  </span>
                </div>
              )}
            </div>
          ) : (
            <div className="text-[11px] text-muted-foreground">{t("quota.unavailable")}</div>
          )
        ) : nonDeepseekOnly ? (
          <div className="text-[11px] text-muted-foreground">
            {t("quota.balanceDeepseekOnly")}
          </div>
        ) : (
          <Link
            to="/settings?tab=models"
            className="block text-[11px] text-primary hover:underline"
          >
            {t("quota.configureDeepseek")}
          </Link>
        )}
      </div>

      <div className="mt-2 space-y-1.5 border-t border-border/60 pt-2">
        <div className="flex items-center justify-between gap-1 text-[11px]">
          <span className="text-muted-foreground">{t("quota.todayTokens")}</span>
          <span className="font-semibold tabular-nums text-sky-600 dark:text-sky-400">
            {formatCompactTokens(todayTokens)}
          </span>
        </div>
        <div
          className="flex items-center justify-between gap-1 text-[11px]"
          title={plan ? t("settings.models.chatgpt.description") : (
            nonDeepseekOnly && todayCostCny === 0 && totalCostCny === 0
              ? t("quota.costDeepseekOnlyTooltip")
              : t("quota.costTooltip", {
                  total: totalCostCny < 0.01 && totalCostCny > 0 ? totalCostCny.toFixed(4) : totalCostCny.toFixed(2),
                })
          )}
        >
          <span className="text-muted-foreground">{t("quota.todayCost")}</span>
          <span
            className="font-semibold tabular-nums text-purple-600 dark:text-purple-400"
            data-testid="quota-today-cost"
          >
            {nonDeepseekOnly && todayCostCny === 0 && totalCostCny === 0
              ? "—"
              : formatEstimatedCny(todayCostCny)}
          </span>
        </div>
        <div className="flex items-center justify-between gap-1 text-[11px]">
          <span className="text-muted-foreground">{t("quota.totalTokens")}</span>
          <span className="tabular-nums text-muted-foreground">
            {formatCompactTokens(totalTokens)}
            {usage && usage.totalRequests > 0
              ? ` (${t("quota.requests", { count: usage.totalRequests })})`
              : ""}
          </span>
        </div>
        {totalTokens > 0 && (
          <div
            data-testid="quota-token-split-bar"
            className="flex h-1.5 w-full overflow-hidden rounded-full bg-muted/60"
          >
            <div
              data-testid="quota-prompt-segment"
              className="h-full bg-sky-500/85 transition-all duration-300"
              style={{ width: `${promptPct}%` }}
            />
            <div
              data-testid="quota-completion-segment"
              className="h-full bg-purple-500/85 transition-all duration-300"
              style={{ width: `${completionPct}%` }}
            />
          </div>
        )}
      </div>
    </div>
  );
}
