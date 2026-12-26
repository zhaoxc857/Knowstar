import { useId, useState } from "react";
import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { ExternalLink, LoaderCircle, RefreshCw, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useSettings, SETTINGS_KEY } from "@/app/useSettings";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardDescription, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, isAppError, type ModelRef, type ProviderView } from "@/lib/ipc";
import { canUseChatGptPlan, chatGptLabel } from "@/lib/chatGpt";
import logo from "./ChatGptLogoWhite.svg";

const PROVIDERS_KEY = ["providers"] as const;
const ACCOUNT_ACTION = ["chatgpt", "account"] as const;
const WELCOME_KEY = "knowstar.chatgpt.planWelcomeSeen";

type AccountAction =
  | { action: "login"; id?: string }
  | { action: "refresh" | "logout" | "remove"; id: string };

async function performAction(input: AccountAction) {
  switch (input.action) {
    case "login":
      return input.id ? api.chatgptSignIn(input.id) : api.chatgptSignIn();
    case "refresh":
      return api.providerFetchModels(input.id);
    case "logout":
      return api.chatgptSignOut(input.id);
    case "remove":
      return api.providerDelete(input.id);
  }
}

function welcomeSeen() {
  try {
    return localStorage.getItem(WELCOME_KEY) === "1";
  } catch {
    return false;
  }
}

function PlanWelcome({ dismiss }: { dismiss: () => void }) {
  const { t } = useTranslation();
  const titleId = useId();
  return (
    <dialog
      ref={(node) => {
        if (node && !node.open) {
          if (node.showModal) node.showModal();
          else node.open = true;
        }
      }}
      aria-labelledby={titleId}
      aria-describedby={titleId + "-description"}
      className="ks-glass-dense m-auto w-[min(26rem,90vw)] rounded-2xl border border-border p-5 text-foreground shadow-xl backdrop:bg-black/40"
      onCancel={dismiss}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        dismiss();
      }}
    >
      <h2 id={titleId} className="text-base font-semibold">{t("settings.models.chatgpt.welcomeTitle")}</h2>
      <p id={titleId + "-description"} className="ks-hint mt-2">{t("settings.models.chatgpt.welcomeBody")}</p>
      <div className="mt-5 flex justify-end">
        <Button onClick={dismiss}>{t("settings.models.chatgpt.gotIt")}</Button>
      </div>
    </dialog>
  );
}

export function ChatGptSettings({ accounts }: { accounts: ProviderView[] }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { settings, update } = useSettings();
  const [remove, setRemove] = useState<ProviderView | null>(null);
  const [seen, setSeen] = useState(welcomeSeen);
  const addAccountId = useId();
  // Keep authorization observable when users switch settings tabs while the browser is open.
  const attempts = useMutationState({
    filters: { mutationKey: ACCOUNT_ACTION },
    select: ({ state }) => ({
      pending: state.status === "pending" ? state.variables as AccountAction : undefined,
      authorized: state.status === "success" && (state.variables as AccountAction).action === "login"
        && canUseChatGptPlan(state.data as ProviderView),
    }),
  });
  const pending = attempts.find((attempt) => attempt.pending)?.pending;
  const action = useMutation({
    mutationKey: ACCOUNT_ACTION,
    mutationFn: performAction,
    onSuccess: async (result, input) => {
      if (!result) return;
      await qc.cancelQueries({ queryKey: PROVIDERS_KEY });
      qc.setQueryData<ProviderView[]>(PROVIDERS_KEY, (previous = []) => {
        if (Array.isArray(result)) {
          return previous.map((p) => p.id === input.id ? { ...p, models: result } : p);
        }
        return previous.some((p) => p.id === result.id)
          ? previous.map((p) => p.id === result.id ? result : p)
          : [...previous, result];
      });
    },
    onSettled: async (_result, _error, input) => {
      if (input.action === "remove" || input.action === "logout") {
        // Local credentials may already be cleared when remote revocation fails.
        await Promise.all([
          qc.invalidateQueries({ queryKey: PROVIDERS_KEY }),
          qc.invalidateQueries({ queryKey: SETTINGS_KEY }),
        ]);
        setRemove(null);
      }
    },
  });
  const cancel = useMutation({ mutationFn: () => api.chatgptCancelLogin() });
  const usage = useMutation({ mutationFn: () => api.chatgptManageUsage() });
  const run = (input: AccountAction) => {
    cancel.reset();
    usage.reset();
    action.mutate(input);
  };
  const error = cancel.error ?? usage.error ?? action.error;
  const cancelled = isAppError(error) && error.code === "chatgpt_cancelled";
  const atLimit = isAppError(error) && error.code === "chatgpt_limit";
  const dismiss = () => {
    setSeen(true);
    try {
      localStorage.setItem(WELCOME_KEY, "1");
    } catch {
      // The webview may disable persistent storage. Keep the in-memory dismissal.
    }
  };

  return (
    <Card className="min-w-0 divide-y divide-border/70 px-4" data-testid="chatgpt-settings">
      <div className="flex flex-wrap items-center justify-between gap-3 py-4">
        <div className="min-w-0 flex-[1_1_18rem]">
          <CardTitle>{t("settings.models.chatgpt.title")}</CardTitle>
          <CardDescription className="mt-1">{t("settings.models.chatgpt.description")}</CardDescription>
        </div>
        {pending?.action === "login" ? (
          <div className="flex flex-wrap items-center gap-2">
            <span role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
              <LoaderCircle aria-hidden className="size-4 motion-safe:animate-spin" />
              {t("settings.models.chatgpt.waiting")}
            </span>
            <Button size="sm" variant="outline" disabled={cancel.isPending} onClick={() => cancel.mutate()}>
              {t("common.cancel")}
            </Button>
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            {accounts.length > 0 && (
              <span id={addAccountId} className="text-xs text-muted-foreground">{t("settings.models.chatgpt.add")}</span>
            )}
            <Button
              data-oai-siwc-button=""
              aria-describedby={accounts.length ? addAccountId : undefined}
              className="h-10 rounded-full bg-black px-4 text-white hover:bg-black/85"
              disabled={!!pending}
              onClick={() => run({ action: "login" })}
            >
              <img src={logo} alt="" width={21} height={21} />
              {t("settings.models.chatgpt.continue")}
            </Button>
          </div>
        )}
      </div>
      {error && !cancelled && (
        <div role="alert" className="flex flex-wrap items-center gap-2 py-3 text-sm text-destructive">
          <span className="min-w-0 flex-[1_1_15rem] break-words">{errorText(error)}</span>
          {atLimit && (
            <Button size="sm" disabled={usage.isPending} onClick={() => usage.mutate()}>
              {t("settings.models.chatgpt.usage")} <ExternalLink aria-hidden />
            </Button>
          )}
        </div>
      )}
      {accounts.map((account) => {
        const connected = account.chatgpt?.connected;
        const enabled = canUseChatGptPlan(account);
        const email = account.chatgpt?.email;
        const distinguish = email && accounts.some((other) => other.id !== account.id && other.chatgpt?.email === email);
        const inUse = Object.values(settings?.roles ?? {}).some((r) => (
          r?.providerId === account.id && account.models.some((model) => model.id === r.model)
        ));
        const status = !connected ? "signedOut" : !enabled ? "notEnabled" : inUse ? "using" : "enabled";
        const label = chatGptLabel(account);
        return (
          <div key={account.id} role="group" aria-label={label} className="space-y-2 py-3">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span className="min-w-0 text-sm font-medium [overflow-wrap:anywhere]">{email || account.name}</span>
              {distinguish && <span className="text-xs text-muted-foreground">{account.name}</span>}
              <Badge className={enabled ? "text-emerald-700 dark:text-emerald-300" : "text-muted-foreground"}>
                {t(`settings.models.chatgpt.${status}`)}
              </Badge>
              {connected && !atLimit && (
                <Button
                  variant="ghost" size="sm" className="ml-auto gap-1 px-1 text-primary"
                  disabled={usage.isPending} onClick={() => usage.mutate()}
                >
                  {t("settings.models.chatgpt.usage")} <ExternalLink aria-hidden />
                </Button>
              )}
            </div>
            {connected && !enabled && <p className="ks-hint">{t("settings.models.chatgpt.permission")}</p>}
            {enabled && (
              <PlanModel
                account={account}
                main={settings?.roles.main}
                disabled={!!pending || !settings}
                refreshing={pending?.action === "refresh" && pending.id === account.id}
                refresh={() => run({ action: "refresh", id: account.id })}
                choose={(model) => update((prev) => ({
                  ...prev,
                  roles: { ...prev.roles, main: { providerId: account.id, model } },
                }))}
              />
            )}
            <div className="flex flex-wrap items-center gap-1">
              <Button variant={enabled ? "ghost" : "outline"} size="sm" disabled={!!pending}
                onClick={() => run({ action: "login", id: account.id })}>
                {t("settings.models.chatgpt.reconnect")}
              </Button>
              {connected && (
                <Button variant="ghost" size="sm" disabled={!!pending} onClick={() => run({ action: "logout", id: account.id })}>
                  {t("settings.models.chatgpt.signOut")}
                </Button>
              )}
              <Button
                className="ml-auto text-muted-foreground hover:text-destructive" variant="ghost" size="icon"
                title={t("settings.models.chatgpt.remove")} aria-label={t("settings.models.chatgpt.remove")}
                disabled={!!pending} onClick={() => setRemove(account)}
              >
                <Trash2 />
              </Button>
            </div>
          </div>
        );
      })}
      <ConfirmModal
        isOpen={!!remove}
        title={t("settings.models.chatgpt.remove")}
        description={t("settings.models.chatgpt.confirmRemove", { account: remove && chatGptLabel(remove) })}
        isPending={pending?.action === "remove"}
        onCancel={() => setRemove(null)}
        onConfirm={() => remove && run({ action: "remove", id: remove.id })}
      />
      {!seen && attempts.some((attempt) => attempt.authorized) && <PlanWelcome dismiss={dismiss} />}
    </Card>
  );
}

function PlanModel({ account, main, disabled, refreshing, refresh, choose }: {
  account: ProviderView;
  main?: ModelRef;
  disabled: boolean;
  refreshing: boolean;
  refresh: () => void;
  choose: (model: string) => void;
}) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState("");
  const current = main?.providerId === account.id ? main.model : undefined;
  const selected = account.models.find((m) => m.id === (selection || current)) ?? account.models[0];
  const refreshLabel = t("settings.models.chatgpt.refresh");
  return (
    <div className="flex flex-wrap items-center gap-2">
      {selected ? (
        <Select
          aria-label={t("settings.models.chatgpt.model")}
          className="min-w-0 flex-[1_1_10rem] truncate"
          value={selected.id}
          onChange={(e) => setSelection(e.target.value)}
          disabled={disabled}
        >
          {account.models.map((model) => (
            <option key={model.id} value={model.id}>{model.displayName || model.id}</option>
          ))}
        </Select>
      ) : (
        <span className="ks-hint flex-1">{t("settings.models.chatgpt.empty")}</span>
      )}
      <Button
        variant="outline" size={selected ? "icon" : "sm"}
        title={refreshLabel} aria-label={refreshLabel} disabled={disabled} onClick={refresh}
      >
        <RefreshCw aria-hidden className={refreshing ? "motion-safe:animate-spin" : ""} />
        {!selected && refreshLabel}
      </Button>
      {selected && (
        <Button
          size="sm" variant="outline" disabled={disabled || selected.id === current}
          onClick={() => choose(selected.id)}
        >
          {t(selected.id === current ? "settings.models.chatgpt.main" : "settings.models.chatgpt.setMain")}
        </Button>
      )}
    </div>
  );
}
