import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { api, type ProviderView } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";

/** Keep the billing context visible at the point where a request is made. */
export function ChatGptUsage({ provider }: { provider: ProviderView }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [error, setError] = useState<string | null>(null);
  if (!provider.hasKey) {
    return (
      <Link className="text-xs font-medium text-primary hover:underline" to="/settings?tab=models">
        ChatGPT · {t("settings.models.chatgpt.reconnect")}
      </Link>
    );
  }
  return (
    <span className="inline-flex max-w-full flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
      <span>{t("settings.models.chatgpt.using")}</span>
      <button
        type="button"
        className="font-medium text-primary underline-offset-2 hover:underline"
        onClick={() => {
          setError(null);
          void api.chatgptManageUsage().catch((err: unknown) => setError(errorText(err)));
        }}
      >
        {t("settings.models.chatgpt.usage")}
      </button>
      {error && <span role="alert" className="break-words text-destructive">{error}</span>}
    </span>
  );
}
