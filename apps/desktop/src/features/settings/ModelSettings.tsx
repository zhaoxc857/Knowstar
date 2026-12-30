import { useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Cpu, Download, HardDrive, KeyRound, Pencil, Plug, Plus, ShieldAlert, Trash2, XCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import { useSettings } from "@/app/useSettings";
import { useErrorText } from "@/lib/errors";
import {
  ANTHROPIC_BASE_URL,
  api,
  DEEPSEEK_BASE_URL,
  GEMINI_BASE_URL,
  isProviderReady,
  LLAMA_CPP_BASE_URL,
  LM_STUDIO_BASE_URL,
  OLLAMA_BASE_URL,
  VLLM_BASE_URL,
  type ModelCaps,
  type ModelRef,
  type ModelRole,
  type ProviderInput,
  type ProviderKind,
  type ProviderView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { canUseChatGptPlan, chatGptLabel } from "@/lib/chatGpt";
import { ChatGptSettings } from "./ChatGptSettings";

const PROVIDERS_KEY = ["providers"] as const;
const SETTINGS_KEY = ["settings"] as const;
const ROLES: ModelRole[] = ["main", "reasoner", "vision", "fast"];
const CAP_KEYS = ["vision", "json", "tools", "reasoning"] as const;

type ManualProviderKind = Exclude<ProviderKind, "chatgpt">;

const PROVIDER_PRESETS: Record<
  ManualProviderKind,
  { name: string; baseUrl: string; urlPlaceholder: string; keyPlaceholder: string }
> = {
  deepseek: {
    name: "DeepSeek",
    baseUrl: DEEPSEEK_BASE_URL,
    urlPlaceholder: DEEPSEEK_BASE_URL,
    keyPlaceholder: "sk-...",
  },
  anthropic: {
    name: "Anthropic",
    baseUrl: ANTHROPIC_BASE_URL,
    urlPlaceholder: ANTHROPIC_BASE_URL,
    keyPlaceholder: "sk-ant-...",
  },
  gemini: {
    name: "Gemini",
    baseUrl: GEMINI_BASE_URL,
    urlPlaceholder: GEMINI_BASE_URL,
    keyPlaceholder: "AIza...",
  },
  local: {
    name: "Ollama",
    baseUrl: OLLAMA_BASE_URL,
    urlPlaceholder: OLLAMA_BASE_URL,
    keyPlaceholder: "",
  },
  openai_compatible: {
    name: "",
    baseUrl: "",
    urlPlaceholder: "https://api.example.com/v1",
    keyPlaceholder: "sk-...",
  },
};

const LOCAL_RUNTIME_PRESETS = [
  { id: "ollama", name: "Ollama", labelKey: "settings.models.localPresets.ollama", baseUrl: OLLAMA_BASE_URL },
  { id: "lmstudio", name: "LM Studio", labelKey: "settings.models.localPresets.lmstudio", baseUrl: LM_STUDIO_BASE_URL },
  { id: "vllm", name: "vLLM", labelKey: "settings.models.localPresets.vllm", baseUrl: VLLM_BASE_URL },
  { id: "llamacpp", name: "llama.cpp", labelKey: "settings.models.localPresets.llamacpp", baseUrl: LLAMA_CPP_BASE_URL },
] as const;

function guessClientModelCaps(modelId: string): ModelCaps {
  const lower = modelId.trim().toLowerCase();
  const tokens = lower.split(/[^a-z0-9]+/).filter(Boolean);
  if (tokens.some((tok) => tok.startsWith("embed") || tok === "bge" || tok.startsWith("rerank"))) {
    return { vision: false, json: false, tools: false, reasoning: false };
  }
  const vision =
    tokens.some((tok) => ["vl", "vision", "llava", "pixtral", "moondream", "internvl", "4o", "omni"].includes(tok)) ||
    (tokens.includes("minicpm") && tokens.includes("v")) ||
    lower.includes("gemma3") ||
    lower.includes("gemma-3");
  const reasoning = tokens.some((tok) =>
    ["r1", "reasoner", "reasoning", "think", "thinking", "qwq", "magistral", "o1", "o3", "o4"].includes(tok),
  );
  return { vision, json: true, tools: true, reasoning };
}

function formatContextWindow(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
  }
  if (tokens >= 1_000) {
    return `${Math.round(tokens / 1_000)}K`;
  }
  return String(tokens);
}

export function ModelSettings() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const { error: settingsError } = useSettings();
  const providers = useQuery({ queryKey: PROVIDERS_KEY, queryFn: api.providersList });
  const [editing, setEditing] = useState<ProviderView | "new" | null>(null);
  const queryError = providers.error ?? settingsError;

  return (
    <div className="flex flex-col gap-6">
      {queryError && (
        <div
          role="alert"
          data-testid="model-settings-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {errorText(queryError)}
        </div>
      )}
      <section>
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-lg font-semibold">{t("settings.models.providers")}</h2>
          {editing === null && (
            <Button size="sm" onClick={() => setEditing("new")}>
              <Plus /> {t("settings.models.addProvider")}
            </Button>
          )}
        </div>
        <div className="flex flex-col gap-3">
          <ChatGptSettings accounts={providers.data?.filter((p) => p.kind === "chatgpt") ?? []} />
          {editing === "new" && <ProviderForm onDone={() => setEditing(null)} />}
          {providers.data?.length === 0 && editing === null && (
            <p className="ks-hint px-1">
              {t("settings.models.noProviders")}
            </p>
          )}
          {providers.data?.filter((p) => p.kind !== "chatgpt").map((p) =>
            editing !== "new" && editing?.id === p.id ? (
              <ProviderForm key={p.id} initial={p} onDone={() => setEditing(null)} />
            ) : (
              <ProviderCard key={p.id} provider={p} onEdit={() => setEditing(p)} />
            ),
          )}
        </div>
      </section>
      <RolesSection providers={providers.data ?? []} />
      <FailoverSection providers={providers.data ?? []} />
      <BudgetGuardSection />
      <AccelerationStatusSection />
    </div>
  );
}

function ProviderForm({ initial, onDone }: { initial?: ProviderView; onDone: () => void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [form, setForm] = useState<ProviderInput & { kind: ManualProviderKind }>(
    initial && initial.kind !== "chatgpt"
      ? { id: initial.id, name: initial.name, kind: initial.kind, baseUrl: initial.baseUrl, apiKey: "" }
      : { name: "DeepSeek", kind: "deepseek", baseUrl: DEEPSEEK_BASE_URL, apiKey: "" },
  );

  const save = useMutation({
    mutationFn: async (input: ProviderInput) => {
      const saved = await api.providerUpsert({ ...input, apiKey: input.apiKey?.trim() || undefined });
      if (isProviderReady(saved) && saved.models.length === 0) {
        await api.providerFetchModels(saved.id).catch(() => undefined);
      }
      return saved;
    },
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: PROVIDERS_KEY });
      onDone();
    },
  });

  const setKind = (kind: ManualProviderKind) =>
    setForm((f) => {
      if (kind === "openai_compatible") {
        return f.kind === "openai_compatible"
          ? { ...f, kind }
          : { ...f, kind, name: "", baseUrl: "" };
      }
      const preset = PROVIDER_PRESETS[kind];
      return { ...f, kind, name: preset.name, baseUrl: preset.baseUrl };
    });

  return (
    <Card className="border-primary/40">
      <CardHeader>
        <CardTitle>{initial ? t("settings.models.editProvider") : t("settings.models.addProvider")}</CardTitle>
      </CardHeader>
      <CardContent>
        <form
          className="grid gap-4 @min-[640px]/workspace:grid-cols-[140px_minmax(0,1fr)] @min-[640px]/workspace:items-center"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate(form);
          }}
        >
          <Label htmlFor="p-kind">{t("settings.models.kind")}</Label>
          <Select id="p-kind" value={form.kind} onChange={(e) => setKind(e.target.value as ManualProviderKind)} disabled={!!initial}>
            <option value="deepseek">{t("settings.models.kinds.deepseek")}</option>
            <option value="anthropic">{t("settings.models.kinds.anthropic")}</option>
            <option value="gemini">{t("settings.models.kinds.gemini")}</option>
            <option value="local">{t("settings.models.kinds.local")}</option>
            <option value="openai_compatible">{t("settings.models.kinds.openai_compatible")}</option>
          </Select>

          {form.kind === "local" && (
            <>
              <Label>{t("settings.models.localRuntimeLabel")}</Label>
              <div className="space-y-1.5">
                <div className="flex flex-wrap gap-1.5">
                  {LOCAL_RUNTIME_PRESETS.map((preset) => {
                    const active = form.baseUrl.trim().replace(/\/+$/, "") === preset.baseUrl;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        data-testid={`local-preset-${preset.id}`}
                        onClick={() =>
                          setForm((prev) => ({
                            ...prev,
                            name: preset.name,
                            baseUrl: preset.baseUrl,
                          }))
                        }
                        className={cn(
                          "rounded-md border px-2.5 py-1 text-xs font-medium transition-colors",
                          active
                            ? "border-primary bg-primary/10 text-primary"
                            : "border-border bg-background hover:bg-accent/60",
                        )}
                      >
                        {t(preset.labelKey)}
                      </button>
                    );
                  })}
                </div>
                <p className="text-xs text-muted-foreground">{t("settings.models.localRuntimeHint")}</p>
              </div>
            </>
          )}

          <Label htmlFor="p-name">{t("settings.models.name")}</Label>
          <Input id="p-name" required value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} />

          <Label htmlFor="p-url">{t("settings.models.baseUrl")}</Label>
          <Input
            id="p-url"
            required
            type="url"
            placeholder={PROVIDER_PRESETS[form.kind].urlPlaceholder}
            value={form.baseUrl}
            onChange={(e) => setForm({ ...form, baseUrl: e.target.value })}
          />

          <Label htmlFor="p-key">{t("settings.models.apiKey")}</Label>
          <div>
            <Input
              id="p-key"
              type="password"
              autoComplete="off"
              placeholder={
                initial?.hasKey
                  ? t("settings.models.apiKeySet")
                  : form.kind === "local"
                    ? t("settings.models.localApiKeyPlaceholder")
                    : PROVIDER_PRESETS[form.kind].keyPlaceholder
              }
              value={form.apiKey}
              onChange={(e) => setForm({ ...form, apiKey: e.target.value })}
            />
            <p className="mt-1 text-xs text-muted-foreground">
              {form.kind === "local"
                ? t("settings.models.localApiKeyHint")
                : t("settings.models.apiKeyHint")}
            </p>
          </div>

          <div className="flex items-center gap-2 @min-[640px]/workspace:col-start-2">
            <Button type="submit" disabled={save.isPending}>
              {save.isPending ? t("common.loading") : t("common.save")}
            </Button>
            <Button type="button" variant="ghost" onClick={onDone}>
              {t("common.cancel")}
            </Button>
            {save.error && <span className="text-sm text-destructive">{errorText(save.error)}</span>}
          </div>
        </form>
      </CardContent>
    </Card>
  );
}

function ProviderCard({ provider, onEdit }: { provider: ProviderView; onEdit: () => void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);
  const [manualModelId, setManualModelId] = useState("");
  const pendingCapsCountRef = useRef(0);
  const latestCapsRef = useRef<Record<string, ModelCaps>>({});
  const refresh = () => qc.invalidateQueries({ queryKey: PROVIDERS_KEY });

  const test = useMutation({ mutationFn: () => api.providerTest(provider.id) });
  const fetchModels = useMutation({ mutationFn: () => api.providerFetchModels(provider.id), onSuccess: refresh });
  const remove = useMutation({
    mutationFn: () => api.providerDelete(provider.id),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: PROVIDERS_KEY }),
        qc.invalidateQueries({ queryKey: SETTINGS_KEY }),
      ]);
    },
  });
  const setCaps = useMutation({
    mutationFn: ({ model, caps }: { model: string; caps: ModelCaps }) =>
      api.providerSetModelCaps(provider.id, model, caps),
    onMutate: () => {
      pendingCapsCountRef.current += 1;
    },
    onSettled: () => {
      pendingCapsCountRef.current = Math.max(0, pendingCapsCountRef.current - 1);
      if (pendingCapsCountRef.current === 0) {
        latestCapsRef.current = {};
        void refresh();
      }
    },
  });

  const handleToggleModelCap = (
    modelId: string,
    fallbackCaps: ModelCaps,
    key: (typeof CAP_KEYS)[number],
    checked: boolean,
  ) => {
    const cachedCaps = qc
      .getQueryData<ProviderView[]>(PROVIDERS_KEY)
      ?.find((p) => p.id === provider.id)
      ?.models.find((mod) => mod.id === modelId)?.caps;
    const baseCaps = latestCapsRef.current[modelId] ?? cachedCaps ?? fallbackCaps;
    const nextCaps: ModelCaps = { ...baseCaps, [key]: checked };
    latestCapsRef.current[modelId] = nextCaps;
    qc.setQueryData<ProviderView[]>(PROVIDERS_KEY, (prev) =>
      prev
        ? prev.map((p) =>
            p.id === provider.id
              ? {
                  ...p,
                  models: p.models.map((mod) =>
                    mod.id === modelId ? { ...mod, caps: nextCaps } : mod,
                  ),
                }
              : p,
          )
        : prev,
    );
    setCaps.mutate({ model: modelId, caps: nextCaps });
  };

  const addManualModel = useMutation({
    mutationFn: async (rawId: string) => {
      const trimmed = rawId.trim();
      const existingModel = provider.models.find((m) => m.id === trimmed);
      const caps = existingModel?.caps ?? guessClientModelCaps(trimmed);
      await api.providerSetModelCaps(provider.id, trimmed, caps);
    },
    onSuccess: async () => {
      setManualModelId("");
      await refresh();
    },
  });

  const error = test.error ?? fetchModels.error ?? remove.error ?? setCaps.error ?? addManualModel.error;

  return (
    <Card>
      <CardHeader className="flex-row flex-wrap items-start justify-between gap-4">
        <div className="min-w-0">
          <CardTitle className="flex flex-wrap items-center gap-2">
            {provider.name}
            <Badge>{t(`settings.models.kinds.${provider.kind}`)}</Badge>
            {provider.hasKey ? (
              <KeyRound className="size-4 text-emerald-500" />
            ) : isProviderReady(provider) ? (
              <Badge
                data-testid={`provider-keyless-badge-${provider.id}`}
                className="gap-1 text-emerald-600 dark:text-emerald-400"
              >
                <HardDrive className="size-3" />
                {t("settings.models.localKeylessBadge")}
              </Badge>
            ) : null}
          </CardTitle>
          <CardDescription className="mt-1 truncate">{provider.baseUrl}</CardDescription>
        </div>
        <div className="flex shrink-0 gap-1">
          <Button size="sm" variant="outline" onClick={() => test.mutate()} disabled={test.isPending}>
            <Plug /> {t("common.test")}
          </Button>
          <Button size="sm" variant="outline" onClick={() => fetchModels.mutate()} disabled={fetchModels.isPending}>
            <Download /> {t("settings.models.fetchModels")}
          </Button>
          <Button size="icon" variant="ghost" title={t("common.edit")} onClick={onEdit}>
            <Pencil />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            title={t("common.delete")}
            disabled={remove.isPending}
            onClick={() => setConfirmDeleteOpen(true)}
          >
            <Trash2 />
          </Button>
        </div>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {test.data && (
          <p className="flex items-center gap-1 text-sm text-emerald-600 dark:text-emerald-400">
            <CheckCircle2 className="size-4" />
            {t("settings.models.testOk", { latency: test.data.latencyMs, count: test.data.modelCount })}
          </p>
        )}
        {error && (
          <p className="flex items-center gap-1 text-sm text-destructive">
            <XCircle className="size-4" /> {errorText(error)}
          </p>
        )}
        <div>
          <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
            <div className="text-sm font-medium">{t("settings.models.models")}</div>
            <div className="flex items-center gap-1.5">
              <Input
                data-testid={`manual-model-input-${provider.id}`}
                aria-label={t("settings.models.addModelPlaceholder")}
                className="h-7 w-52 font-mono text-xs"
                placeholder={t("settings.models.addModelPlaceholder")}
                value={manualModelId}
                onChange={(e) => setManualModelId(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && manualModelId.trim()) {
                    e.preventDefault();
                    addManualModel.mutate(manualModelId);
                  }
                }}
              />
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid={`manual-model-add-${provider.id}`}
                className="h-7 px-2.5 text-xs"
                disabled={!manualModelId.trim() || addManualModel.isPending}
                onClick={() => addManualModel.mutate(manualModelId)}
              >
                <Plus className="size-3" />
                {t("settings.models.addModelBtn")}
              </Button>
            </div>
          </div>
          {provider.models.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("settings.models.noModels")}</p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-sm">
                <thead>
                  <tr className="text-left text-xs text-muted-foreground">
                    <th className="py-1 font-normal">{t("settings.models.modelId")}</th>
                    {CAP_KEYS.map((k) => (
                      <th key={k} className="w-16 py-1 text-center font-normal">
                        {t(`settings.models.caps.${k}`)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {provider.models.map((m) => {
                    const ctxLabel = formatContextWindow(m.caps.contextWindow);
                    return (
                      <tr key={m.id} className="border-t border-border">
                        <td className="py-1.5 font-mono text-xs">
                          <span>{m.id}</span>
                          {ctxLabel && (
                            <Badge className="ml-2 font-sans text-[10px] text-muted-foreground">{ctxLabel}</Badge>
                          )}
                        </td>
                        {CAP_KEYS.map((k) => (
                          <td key={k} className="text-center">
                            <input
                              type="checkbox"
                              aria-label={`${m.id} ${k}`}
                              className="accent-primary"
                              checked={m.caps[k]}
                              onChange={(e) =>
                                handleToggleModelCap(m.id, m.caps, k, e.target.checked)
                              }
                            />
                          </td>
                        ))}
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </CardContent>
      <ConfirmModal
        isOpen={confirmDeleteOpen}
        title={t("common.delete")}
        description={t("settings.models.deleteConfirm", { name: provider.name })}
        isPending={remove.isPending}
        onCancel={() => setConfirmDeleteOpen(false)}
        onConfirm={() =>
          remove.mutate(undefined, {
            onSettled: () => setConfirmDeleteOpen(false),
          })
        }
      />
    </Card>
  );
}

function RoleModelOptions({ providers, current }: { providers: ProviderView[]; current?: ModelRef }) {
  const { t } = useTranslation();

  return providers.map((provider) => {
    const { id, kind, models } = provider;
    const chatGpt = kind === "chatgpt";
    const active = current?.providerId === id ? current.model : undefined;
    const label = chatGpt ? chatGptLabel(provider) : provider.name;
    if (chatGpt && !canUseChatGptPlan(provider)) {
      // Retain the existing binding for a signed-out account, but never offer
      // stale cached models as new role or fallback choices.
      return active ? (
        <option key={id} value={id + "::" + active} disabled>
          {label} · {models.find((model) => model.id === active)?.displayName || active} · {t("settings.models.chatgpt.unavailable")}
        </option>
      ) : null;
    }
    return (
      <optgroup key={id} label={label}>
        {active && !models.some((model) => model.id === active) && (
          <option value={id + "::" + active} disabled={chatGpt}>
            {active}{chatGpt ? " · " + t("settings.models.chatgpt.unavailable") : ""}
          </option>
        )}
        {models.map((model) => (
          <option key={model.id} value={id + "::" + model.id}>
            {model.displayName || model.id}
          </option>
        ))}
      </optgroup>
    );
  });
}

function RolesSection({ providers }: { providers: ProviderView[] }) {
  const { t } = useTranslation();
  const { settings, update } = useSettings();
  if (!settings) return null;

  const encode = (providerId: string, model: string) => `${providerId}::${model}`;

  return (
    <section>
      <h2 className="text-lg font-semibold">{t("settings.models.roles")}</h2>
      <p className="mb-3 mt-1 text-sm text-muted-foreground">{t("settings.models.rolesDesc")}</p>
      <Card className="@container">
        <CardContent className="grid gap-x-4 gap-y-2 pt-5 @lg:grid-cols-[180px_minmax(0,1fr)] @lg:items-center @lg:gap-y-4">
          {ROLES.map((role) => {
            const current = settings.roles[role];
            const value = current ? encode(current.providerId, current.model) : "";
            const boundProvider = current
              ? providers.find((p) => p.id === current.providerId)
              : undefined;
            const caps = current
              ? boundProvider?.models.find((m) => m.id === current.model)?.caps
              : undefined;
            return (
              <div key={role} className="contents">
                <div>
                  <Label htmlFor={`role-${role}`}>{t(`settings.models.role.${role}`)}</Label>
                  <p className="mt-1 text-xs text-muted-foreground">{t(`settings.models.roleDesc.${role}`)}</p>
                </div>
                <div className="mb-2 flex min-w-0 flex-wrap items-center gap-2 @lg:mb-0">
                  <Select
                    className="min-w-0 flex-[1_1_13rem] truncate"
                    id={`role-${role}`}
                    value={value}
                    onChange={(e) => {
                      const nextVal = e.target.value;
                      update((prev) => {
                        const roles = { ...prev.roles };
                        if (!nextVal) delete roles[role];
                        else {
                          const [providerId, ...rest] = nextVal.split("::");
                          roles[role] = { providerId, model: rest.join("::") };
                        }
                        return { ...prev, roles };
                      });
                    }}
                  >
                    <option value="">{t("common.none")}</option>
                    {current && !boundProvider && (
                      <option value={value}>{current.model}</option>
                    )}
                    <RoleModelOptions providers={providers} current={current} />
                  </Select>
                  <div className="flex flex-wrap gap-1">
                    {caps &&
                      CAP_KEYS.filter((k) => caps[k]).map((k) => <Badge key={k}>{t(`settings.models.caps.${k}`)}</Badge>)}
                    {(() => {
                      const ctxLabel = formatContextWindow(caps?.contextWindow);
                      return ctxLabel ? <Badge className="text-muted-foreground">{ctxLabel}</Badge> : null;
                    })()}
                  </div>
                </div>
              </div>
            );
          })}
        </CardContent>
      </Card>
    </section>
  );
}

function FailoverSection({ providers }: { providers: ProviderView[] }) {
  const { t } = useTranslation();
  const { settings, update } = useSettings();
  if (!settings) return null;

  const encode = (providerId: string, model: string) => `${providerId}::${model}`;
  const fallbacks = settings.roleFallbacks ?? {};
  const backupProviders = providers.filter((p) => p.kind !== "chatgpt");
  const planAccounts = new Set(providers.filter((p) => p.kind === "chatgpt").map((p) => p.id));

  return (
    <section data-testid="model-failover-section">
      <h2 className="text-lg font-semibold">{t("settings.models.failover.title")}</h2>
      <p className="mb-3 mt-1 text-sm text-muted-foreground">{t("settings.models.failover.desc")}</p>
      {planAccounts.size > 0 && (
        <p id="chatgpt-failover-note" className="ks-hint mb-3">{t("settings.models.chatgpt.noFailover")}</p>
      )}
      <Card className="@container">
        <CardContent className="grid gap-x-4 gap-y-2 pt-5 @lg:grid-cols-[180px_minmax(0,1fr)] @lg:items-center @lg:gap-y-4">
          {ROLES.map((role) => {
            const primary = settings.roles[role] ?? settings.roles.main;
            const usesPlan = !!primary && planAccounts.has(primary.providerId);
            const backup = fallbacks[role];
            const current = usesPlan || (backup && planAccounts.has(backup.providerId)) ? undefined : backup;
            const value = current ? encode(current.providerId, current.model) : "";
            const boundProvider = current
              ? providers.find((p) => p.id === current.providerId)
              : undefined;
            const roleLabel = t(`settings.models.role.${role}`);
            return (
              <div key={role} className="contents">
                <div>
                  <Label htmlFor={`fallback-${role}`}>
                    {t("settings.models.failover.label", { role: roleLabel })}
                  </Label>
                </div>
                <div className="mb-2 flex min-w-0 flex-wrap items-center gap-2 @lg:mb-0">
                  <Select
                    className="min-w-0 flex-[1_1_13rem] truncate"
                    id={`fallback-${role}`}
                    value={value}
                    disabled={usesPlan}
                    aria-describedby={usesPlan ? "chatgpt-failover-note" : undefined}
                    onChange={(e) => {
                      const nextVal = e.target.value;
                      update((prev) => {
                        const nextFallbacks = { ...(prev.roleFallbacks ?? {}) };
                        if (!nextVal) {
                          delete nextFallbacks[role];
                        } else {
                          const [providerId, ...rest] = nextVal.split("::");
                          nextFallbacks[role] = { providerId, model: rest.join("::") };
                        }
                        return { ...prev, roleFallbacks: nextFallbacks };
                      });
                    }}
                  >
                    <option value="">{t(usesPlan ? "settings.models.chatgpt.noBackup" : "settings.models.failover.none")}</option>
                    {current && !boundProvider && (
                      <option value={value}>{current.model}</option>
                    )}
                    <RoleModelOptions providers={backupProviders} current={current} />
                  </Select>
                </div>
              </div>
            );
          })}
        </CardContent>
      </Card>
    </section>
  );
}

function BudgetGuardSection() {
  const { t } = useTranslation();
  const { settings, update } = useSettings();
  const [budgetDraft, setBudgetDraft] = useState<string | null>(null);
  const [budgetError, setBudgetError] = useState<string | null>(null);
  const [budgetSaved, setBudgetSaved] = useState(false);

  if (!settings) return null;

  const budgetVal =
    budgetDraft ?? (settings.monthlyBudgetCny != null ? String(settings.monthlyBudgetCny) : "");

  const commitBudget = (raw: string) => {
    setBudgetSaved(false);
    const trimmed = raw.trim();
    if (!trimmed) {
      setBudgetError(null);
      setBudgetDraft(null);
      if (settings.monthlyBudgetCny != null) {
        update((prev) => ({ ...prev, monthlyBudgetCny: null }));
        setBudgetSaved(true);
      }
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed) || parsed < 0) {
      setBudgetError(t("settings.models.budget.invalid"));
      return;
    }
    setBudgetError(null);
    setBudgetDraft(null);
    update((prev) => ({ ...prev, monthlyBudgetCny: parsed }));
    setBudgetSaved(true);
  };

  return (
    <section data-testid="model-budget-section">
      <div className="flex items-center gap-2">
        <ShieldAlert className="size-4 text-amber-500" />
        <h2 className="text-lg font-semibold">{t("settings.models.budget.title")}</h2>
      </div>
      <p className="mb-3 mt-1 text-sm text-muted-foreground">{t("settings.models.budget.desc")}</p>
      <Card>
        <CardContent className="flex flex-col gap-4 pt-5">
          <div className="grid gap-3 @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
            <Label htmlFor="monthly-budget-cny">{t("settings.models.budget.limitLabel")}</Label>
            <div className="flex flex-wrap items-center gap-2">
              <Input
                id="monthly-budget-cny"
                type="number"
                min="0"
                step="1"
                className="max-w-[220px]"
                placeholder={t("settings.models.budget.limitPlaceholder")}
                value={budgetVal}
                onChange={(e) => {
                  setBudgetDraft(e.target.value);
                  setBudgetError(null);
                  setBudgetSaved(false);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    commitBudget(budgetVal);
                  }
                }}
              />
              <Button type="button" size="sm" variant="outline" onClick={() => commitBudget(budgetVal)}>
                {t("settings.models.budget.apply")}
              </Button>
              {settings.monthlyBudgetCny != null && (
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    setBudgetDraft(null);
                    setBudgetError(null);
                    update((prev) => ({ ...prev, monthlyBudgetCny: null }));
                    setBudgetSaved(true);
                  }}
                >
                  {t("settings.models.budget.clear")}
                </Button>
              )}
            </div>
          </div>
          {budgetError && (
            <p role="alert" className="text-xs text-destructive">
              {budgetError}
            </p>
          )}
          {budgetSaved && !budgetError && (
            <p className="text-xs text-emerald-600 dark:text-emerald-400">
              {t("settings.models.budget.saved")}
            </p>
          )}
          <div className="flex items-start gap-2.5">
            <input
              id="budget-hard-stop"
              type="checkbox"
              className="mt-1 accent-primary"
              checked={Boolean(settings.budgetHardStop)}
              onChange={(e) => {
                const checked = e.target.checked;
                update((prev) => ({ ...prev, budgetHardStop: checked }));
              }}
            />
            <div>
              <Label htmlFor="budget-hard-stop" className="cursor-pointer">
                {t("settings.models.budget.hardStopLabel")}
              </Label>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {t("settings.models.budget.hardStopHint")}
              </p>
            </div>
          </div>
        </CardContent>
      </Card>
    </section>
  );
}

function AccelerationStatusSection() {
  const { t } = useTranslation();
  const sidecarQuery = useQuery({
    queryKey: ["sidecarPing"],
    queryFn: async () => {
      try {
        return (await api.sidecarPing()) ?? null;
      } catch {
        return null;
      }
    },
    staleTime: 30_000,
    retry: false,
  });

  const info = sidecarQuery.data;
  const ep = info?.executionProvider;

  return (
    <section data-testid="model-acceleration-section">
      <div className="flex items-center gap-2">
        <Cpu className="size-4 text-primary" />
        <h2 className="text-lg font-semibold">{t("settings.models.acceleration.title")}</h2>
      </div>
      <p className="mb-3 mt-1 text-sm text-muted-foreground">
        {t("settings.models.acceleration.desc")}
      </p>
      <Card>
        <CardContent className="grid gap-3 pt-5 text-sm @min-[640px]/workspace:grid-cols-[220px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
          <span className="text-muted-foreground">
            {t("settings.models.acceleration.providerLabel")}
          </span>
          <div>
            <Badge data-testid="sidecar-execution-provider">
              {sidecarQuery.isLoading
                ? t("settings.models.acceleration.detecting")
                : ep || t("settings.models.acceleration.unavailable")}
            </Badge>
          </div>
          <span className="text-muted-foreground">
            {t("settings.models.acceleration.rerankerLabel")}
          </span>
          <div>
            <Badge data-testid="sidecar-reranker-status">
              {sidecarQuery.isLoading
                ? t("settings.models.acceleration.detecting")
                : info?.rerankerReady
                  ? t("settings.models.acceleration.rerankerReady")
                  : t("settings.models.acceleration.rerankerFallback")}
            </Badge>
          </div>
        </CardContent>
      </Card>
    </section>
  );
}
