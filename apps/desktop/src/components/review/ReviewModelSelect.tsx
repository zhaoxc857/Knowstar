import { useId } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Label, Select } from "@/components/ui/form";
import { canUseChatGptPlan, chatGptLabel } from "@/lib/chatGpt";
import { api, isProviderReady, type ModelRef } from "@/lib/ipc";

interface Props {
  value: ModelRef | null;
  onChange: (next: ModelRef | null) => void;
  disabled?: boolean;
  defaultModel?: string;
}

function key(ref: ModelRef) {
  return JSON.stringify([ref.providerId, ref.model]);
}

export function ReviewModelSelect({ value, onChange, disabled, defaultModel }: Props) {
  const { t } = useTranslation();
  const id = useId();
  const providers = useQuery({
    queryKey: ["providers"],
    queryFn: api.providersList,
    staleTime: 30_000,
    retry: false,
  });
  const choices = (providers.data ?? []).flatMap((provider) => {
    const chat = provider.kind === "chatgpt";
    if (chat ? !canUseChatGptPlan(provider) : !isProviderReady(provider)) return [];
    const source = chat ? chatGptLabel(provider) : provider.name;
    return provider.models.map(({ id, displayName }) => {
      const ref = { providerId: provider.id, model: id };
      return { ref, key: key(ref), label: source + " · " + (displayName || id) };
    });
  });
  const selected = value ? key(value) : "";
  return (
    <div className="w-full min-w-0 space-y-1.5">
      <Label htmlFor={id}>{t("review.v1.model")}</Label>
      <Select
        className="min-w-0 truncate px-2"
        id={id}
        data-testid="review-model-select"
        disabled={disabled}
        value={selected}
        onChange={(e) => {
          const next = e.currentTarget.value;
          if (!next) return onChange(null);
          const choice = choices.find((item) => item.key === next);
          if (choice) onChange(choice.ref);
        }}
      >
        <option value="">
          {t("review.v1.defaultModel")}
          {!value && defaultModel && " · " + defaultModel}
        </option>
        {value && !choices.some((c) => c.key === selected) && (
          <option value={selected} disabled>
            {value.model} · {t("review.v1.unavailableModel")}
          </option>
        )}
        {choices.map((c) => (
          <option key={c.key} value={c.key}>
            {c.label}
          </option>
        ))}
      </Select>
      {providers.isError && (
        <button
          className="text-xs text-primary underline"
          type="button"
          onClick={() => void providers.refetch()}
        >
          {t("review.v1.reloadModels")}
        </button>
      )}
    </div>
  );
}
