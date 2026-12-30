import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { estimatedPrice } from "@/lib/cost";
import { api, isAppError, type RunSkillRequest } from "@/lib/ipc";

interface CostPreviewProps {
  request: RunSkillRequest;
  testId: string;
  onNavigateAway?: () => void;
}

export function CostPreview({ request, testId, onNavigateAway }: CostPreviewProps) {
  const { t } = useTranslation();
  // Forms rebuild equivalent objects on render. Debounce by value and never show a previous quote.
  const key = JSON.stringify(request);
  const [settledKey, setSettledKey] = useState<string>();
  useEffect(() => {
    const timer = window.setTimeout(() => setSettledKey(key), 250);
    return () => window.clearTimeout(timer);
  }, [key]);

  const ready = key === settledKey;
  const quote = useQuery({
    queryKey: ["cost-estimate", ready ? request : null],
    queryFn: () => api.skillEstimateCost(request),
    enabled: ready,
    retry: false,
  });
  const price = estimatedPrice(quote.data);
  const needsModel = isAppError(quote.error) &&
    (quote.error.code === "role_not_configured" || quote.error.code === "no_api_key");

  return (
    <div
      data-testid={testId}
      role="status"
      className="mr-auto min-w-0 text-xs leading-5 tabular-nums text-muted-foreground"
    >
      {!ready || quote.isFetching ? (
        t("generate.estimatingCost")
      ) : needsModel ? (
        <Link
          to="/settings?tab=models"
          onClick={onNavigateAway}
          className="font-medium text-primary-text hover:underline"
        >
          {t("generate.configureModel")}
        </Link>
      ) : quote.isError || !price ? (
        t("generate.costUnavailable")
      ) : (
        t("generate.estimateCostCny", { cost: price })
      )}
    </div>
  );
}
