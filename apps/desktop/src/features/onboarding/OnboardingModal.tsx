import { invalidateAfterMaterialOrCourseMutation } from "@/lib/learningCacheSync";
import { useEffect, useRef, useState } from "react";
import { useIsMutating, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChatGptSettings } from "@/features/settings/ChatGptSettings";
import { open } from "@tauri-apps/plugin-dialog";
import { materialImportQueue } from "@/lib/materialImportQueue";
import {
  CheckCircle2,
  Download,
  FileUp,
  Languages,
  Loader2,
  RotateCcw,
  Wand2,
  X,
  XCircle,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY, useSettings } from "@/app/useSettings";
import { BrandLogo } from "@/components/BrandLogo";
import { Button } from "@/components/ui/button";
import { Input, Label } from "@/components/ui/form";
import { LANG_LABELS, SUPPORTED_LANGS, type Lang } from "@/i18n";
import { useErrorText } from "@/lib/errors";
import {
  ANTHROPIC_BASE_URL,
  api,
  DEEPSEEK_BASE_URL,
  GEMINI_BASE_URL,
  isProviderReady,
  OLLAMA_BASE_URL,
  type AppSettings,
  type ImportEvent,
  type Material,
  type ProviderKind,
  type ProviderView,
  type SidecarProgress,
  type Theme,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useNavigate } from "react-router";
import { FirstLesson } from "./FirstLesson";

export const OPEN_ONBOARDING_EVENT = "knowstar:open-onboarding";

export function dispatchOpenOnboarding(): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(OPEN_ONBOARDING_EVENT));
  }
}

export interface OnboardingModalProps {
  isOpen: boolean;
  onClose: () => void;
}

type OnboardingPreset = "deepseek" | "anthropic" | "gemini" | "local" | "custom";

const ONBOARDING_PRESETS: Record<
  Exclude<OnboardingPreset, "custom">,
  { kind: ProviderKind; name: string; baseUrl: string; modelId: string }
> = {
  deepseek: {
    kind: "deepseek",
    name: "DeepSeek",
    baseUrl: DEEPSEEK_BASE_URL,
    modelId: "deepseek-chat",
  },
  anthropic: {
    kind: "anthropic",
    name: "Anthropic",
    baseUrl: ANTHROPIC_BASE_URL,
    modelId: "claude-sonnet-4-20250514",
  },
  gemini: {
    kind: "gemini",
    name: "Gemini",
    baseUrl: GEMINI_BASE_URL,
    modelId: "gemini-2.5-flash",
  },
  local: {
    kind: "local",
    name: "Ollama",
    baseUrl: OLLAMA_BASE_URL,
    modelId: "qwen2.5:7b",
  },
};

const PRESET_NAMES = new Set(["DeepSeek", "Anthropic", "Gemini", "Ollama"]);
const PRESET_URLS = new Set([DEEPSEEK_BASE_URL, ANTHROPIC_BASE_URL, GEMINI_BASE_URL, OLLAMA_BASE_URL]);
const PRESET_MODELS = new Set([
  "deepseek-chat",
  "claude-sonnet-4-20250514",
  "gemini-2.5-flash",
  "qwen2.5:7b",
]);

const THEMES: Theme[] = ["system", "light", "dark"];

export function OnboardingModal({ isOpen, onClose }: OnboardingModalProps) {
  if (!isOpen) return null;
  return <OnboardingModalBody onClose={onClose} />;
}

function OnboardingModalBody({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { settings, update } = useSettings();

  const [step, setStep] = useState<1 | 2 | 3>(1);
  const navigate = useNavigate();
  const [directImport, setDirectImport] = useState(false);
  const [finishing, setFinishing] = useState(false);

  // Step 2: Choose a plan connection or API credentials.
  const [showPlan, setShowPlan] = useState(false);
  const connecting = useIsMutating({ mutationKey: ["chatgpt", "account"] }) > 0;
  const [preset, setPreset] = useState<OnboardingPreset>("deepseek");
  const [providerName, setProviderName] = useState("DeepSeek");
  const [baseUrl, setBaseUrl] = useState(DEEPSEEK_BASE_URL);
  const [apiKey, setApiKey] = useState("");
  const [modelId, setModelId] = useState("deepseek-chat");
  const [modelConfigDirty, setModelConfigDirty] = useState(false);
  const [testingModel, setTestingModel] = useState(false);
  const [modelSuccess, setModelSuccess] = useState<string | null>(null);
  const [modelError, setModelError] = useState<string | null>(null);

  // Step 3: Material import
  const [importingMaterial, setImportingMaterial] = useState(false);
  const [importedMaterial, setImportedMaterial] = useState<Material | null>(null);
  const [importProgress, setImportProgress] = useState<string | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const lastUpsertedProviderRef = useRef<ProviderView | null>(null);
  const mountedRef = useRef(true);

  // Offline AI models (Lite installer on-demand download)
  const [downloadingModels, setDownloadingModels] = useState(false);
  const [modelDownloadProgress, setModelDownloadProgress] = useState<SidecarProgress | null>(null);
  const [modelDownloadError, setModelDownloadError] = useState<string | null>(null);
  const [modelDownloadReady, setModelDownloadReady] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const providersQuery = useQuery({
    queryKey: ["providers"],
    queryFn: async () => (await api.providersList()) ?? [],
  });

  const sidecarQuery = useQuery({
    queryKey: ["sidecarPing"],
    queryFn: async () => (await api.sidecarPing()) ?? null,
    staleTime: 30_000,
    retry: false,
  });

  const sidecarInfo = sidecarQuery.data;
  const hasMissingModels = Boolean(
    sidecarInfo?.bgeM3Ready === false,
  );
  const showOfflineModelsCard =
    hasMissingModels || downloadingModels || modelDownloadReady || Boolean(modelDownloadError);
  const modelDownloadPercent =
    modelDownloadProgress && modelDownloadProgress.total > 0
      ? Math.min(
          100,
          Math.max(0, Math.round((modelDownloadProgress.done / modelDownloadProgress.total) * 100)),
        )
      : 0;

  const handleDownloadOfflineModels = async () => {
    if (downloadingModels) return;
    setDownloadingModels(true);
    setModelDownloadError(null);
    setModelDownloadReady(false);
    setModelDownloadProgress({ id: 0, stage: "download_models", done: 0, total: 100 });
    try {
      const res = await api.sidecarDownloadModels({ only: "all", force: false }, (ev) => {
        if (mountedRef.current) {
          setModelDownloadProgress(ev);
        }
      });
      if (mountedRef.current) {
        setModelDownloadReady(Boolean(res.bgeM3Ready));
        setModelDownloadProgress({ id: 0, stage: "download_models", done: 100, total: 100 });
      }
      await qc.invalidateQueries({ queryKey: ["sidecarPing"] });
    } catch (err) {
      if (mountedRef.current) {
        setModelDownloadError(errorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setDownloadingModels(false);
      }
    }
  };

  const renderOfflineModelsCard = () => {
    if (!showOfflineModelsCard) return null;
    const bgeReady = Boolean(sidecarInfo?.bgeM3Ready || modelDownloadReady);
    const ocrReady = Boolean(sidecarInfo?.rapidocrReady);

    return (
      <div
        data-testid="onboarding-models-card"
        className="space-y-3 rounded-xl border border-primary/25 bg-primary/5 p-4"
      >
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="space-y-0.5">
            <h4 className="flex items-center gap-1.5 text-xs font-semibold text-foreground">
              <Download className="size-3.5 text-primary" />
              {t("onboarding.models.title")}
            </h4>
            <p className="ks-hint text-[13px]">
              {t("onboarding.models.desc")}
            </p>
          </div>
        </div>

        <div className="grid gap-2 sm:grid-cols-2">
          <div className="flex items-center justify-between rounded-lg border border-border/80 bg-background/70 px-2.5 py-1.5 text-[11px]">
            <span className="font-medium">{t("settings.modelBgeM3")}</span>
            <span
              className={
                bgeReady
                  ? "inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400"
                  : "inline-flex items-center gap-1 text-amber-600 dark:text-amber-400"
              }
            >
              {bgeReady ? <CheckCircle2 className="size-3" /> : <XCircle className="size-3" />}
              {bgeReady ? t("settings.modelReady") : t("settings.modelMissing")}
            </span>
          </div>
          <div className="flex items-center justify-between rounded-lg border border-border/80 bg-background/70 px-2.5 py-1.5 text-[11px]">
            <span className="font-medium">{t("settings.modelRapidOcr")}</span>
            <span
              className={
                ocrReady
                  ? "inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400"
                  : "inline-flex items-center gap-1 text-amber-600 dark:text-amber-400"
              }
            >
              {ocrReady ? <CheckCircle2 className="size-3" /> : <XCircle className="size-3" />}
              {ocrReady ? t("settings.modelReady") : t("settings.ocrUnavailable")}
            </span>
          </div>
        </div>

        {downloadingModels && (
          <div className="space-y-1.5">
            <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
              <div
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={modelDownloadPercent}
                data-testid="onboarding-models-progress-bar"
                className="h-full rounded-full bg-primary transition-[width] duration-200"
                style={{ width: `${modelDownloadPercent}%` }}
              />
            </div>
            <p className="text-[11px] text-muted-foreground">
              {t("onboarding.models.progressDetail", {
                done: modelDownloadProgress?.done ?? 0,
                total: modelDownloadProgress?.total ?? 100,
                percent: modelDownloadPercent,
              })}
            </p>
          </div>
        )}

        {bgeReady && !downloadingModels && (
          <div
            role="status"
            data-testid="onboarding-models-ready"
            className="flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300"
          >
            <CheckCircle2 className="size-3.5 shrink-0" />
            <span>{t("onboarding.models.ready")}</span>
          </div>
        )}

        {modelDownloadError && (
          <div
            role="alert"
            data-testid="onboarding-models-error"
            className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            <span>{modelDownloadError}</span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-testid="onboarding-models-retry-btn"
              disabled={downloadingModels}
              onClick={() => void handleDownloadOfflineModels()}
              className="h-7 px-2.5 text-xs"
            >
              <RotateCcw className="size-3" />
              {t("onboarding.models.retry")}
            </Button>
          </div>
        )}

        {!bgeReady && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <Button
              type="button"
              size="sm"
              data-testid="onboarding-download-models-btn"
              disabled={downloadingModels}
              onClick={() => void handleDownloadOfflineModels()}
            >
              {downloadingModels ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <Download className="size-3.5" />
              )}
              {downloadingModels
                ? t("onboarding.models.downloading", { percent: modelDownloadPercent })
                : modelDownloadError
                  ? t("onboarding.models.retry")
                  : t("onboarding.models.downloadCta")}
            </Button>
            <span className="text-[11px] text-muted-foreground">
              {t("onboarding.models.laterHint")}
            </span>
          </div>
        )}
      </div>
    );
  };

  const isBusy = finishing || testingModel || importingMaterial || (showPlan && connecting);

  const completeAndClose = async () => {
    if (finishing) return;
    setFinishing(true);
    try {
      const base = qc.getQueryData<AppSettings>(SETTINGS_KEY) ?? settings;
      if (base && base.onboardingCompleted !== true) {
        const next: AppSettings = { ...base, onboardingCompleted: true };
        qc.setQueryData(SETTINGS_KEY, next);
        await api.settingsSet(next);
        void qc.invalidateQueries({ queryKey: SETTINGS_KEY });
      }
    } catch {
      // Non-blocking: close modal even if persisting fails
    } finally {
      setFinishing(false);
      onClose();
    }
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.key === "Escape" && !isBusy && !e.defaultPrevented &&
        !document.querySelector('dialog[open], [data-testid="confirm-modal"]')
      ) {
        void completeAndClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isBusy]);

  const selectPreset = (nextPreset: OnboardingPreset) => {
    setShowPlan(false);
    setPreset(nextPreset);
    setModelConfigDirty(true);
    setModelError(null);
    setModelSuccess(null);
    if (nextPreset !== "custom") {
      const def = ONBOARDING_PRESETS[nextPreset];
      setProviderName(def.name);
      setBaseUrl(def.baseUrl);
      setModelId(def.modelId);
    } else {
      setProviderName((cur) => (PRESET_NAMES.has(cur) ? "OpenAI Compatible" : cur));
      setBaseUrl((cur) => (PRESET_URLS.has(cur) ? "" : cur));
      setModelId((cur) => (PRESET_MODELS.has(cur) ? "" : cur));
    }
  };

  const handleSaveAndTestModel = async (): Promise<boolean> => {
    if (testingModel) return false;
    setModelError(null);
    setModelSuccess(null);

    const trimmedName = providerName.trim();
    const trimmedUrl = baseUrl.trim();
    const trimmedKey = apiKey.trim();
    const trimmedModel = modelId.trim();
    const kind: ProviderKind =
      preset === "custom" ? "openai_compatible" : ONBOARDING_PRESETS[preset].kind;

    const existing =
      (providersQuery.data ?? []).find(
        (p) => p.kind === kind && p.baseUrl === trimmedUrl,
      ) ??
      (lastUpsertedProviderRef.current &&
      lastUpsertedProviderRef.current.kind === kind &&
      lastUpsertedProviderRef.current.baseUrl === trimmedUrl
        ? lastUpsertedProviderRef.current
        : undefined);

    const requiresKey = !isProviderReady({
      kind,
      hasKey: Boolean(existing?.hasKey),
      baseUrl: trimmedUrl,
    });

    if (
      !trimmedName ||
      !trimmedUrl ||
      (requiresKey && !trimmedKey) ||
      (!trimmedModel && kind !== "local")
    ) {
      setModelError(t("errors.invalid_input"));
      return false;
    }

    setTestingModel(true);
    try {
      const saved = await api.providerUpsert({
        id: existing?.id,
        name: trimmedName,
        kind,
        baseUrl: trimmedUrl,
        ...(trimmedKey ? { apiKey: trimmedKey } : {}),
      });
      const fetchedModels = await api.providerFetchModels(saved.id).catch(() => undefined);
      const hydratedSaved: ProviderView =
        fetchedModels && fetchedModels.length > 0
          ? { ...saved, models: fetchedModels }
          : saved;
      const resolvedModel =
        kind === "local" &&
        fetchedModels &&
        fetchedModels.length > 0 &&
        (!trimmedModel ||
          (!fetchedModels.some((m) => m.id === trimmedModel) && PRESET_MODELS.has(trimmedModel)))
          ? fetchedModels[0].id
          : trimmedModel;
      if (!resolvedModel) {
        setModelError(t("errors.invalid_input"));
        return false;
      }
      if (resolvedModel !== modelId) {
        setModelId(resolvedModel);
      }
      lastUpsertedProviderRef.current = hydratedSaved;
      qc.setQueryData<ProviderView[]>(["providers"], (prev) => {
        const list = prev ?? [];
        const idx = list.findIndex((p) => p.id === hydratedSaved.id);
        return idx >= 0
          ? list.map((p, i) => (i === idx ? hydratedSaved : p))
          : [...list, hydratedSaved];
      });
      await qc.invalidateQueries({ queryKey: ["providers"] });
      const testRes = await api.providerTest(saved.id);
      const base = qc.getQueryData<AppSettings>(SETTINGS_KEY) ?? settings;
      if (base) {
        const next: AppSettings = {
          ...base,
          roles: {
            ...base.roles,
            main: { providerId: saved.id, model: resolvedModel },
          },
        };
        qc.setQueryData(SETTINGS_KEY, next);
        await api.settingsSet(next);
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["providers"] }),
        qc.invalidateQueries({ queryKey: SETTINGS_KEY }),
      ]);
      setApiKey("");
      setModelConfigDirty(false);
      setModelSuccess(t("onboarding.testSuccess", { latency: testRes.latencyMs }));
      return true;
    } catch (err) {
      setModelError(errorText(err));
      return false;
    } finally {
      setTestingModel(false);
    }
  };

  const handleStep2Next = async () => {
    if (isBusy) return;
    if (!showPlan && (apiKey.trim().length > 0 || modelConfigDirty)) {
      const ok = await handleSaveAndTestModel();
      if (!ok) return;
    }
    setStep(3);
  };

  const handleImportFirstMaterial = () => materialImportQueue(qc).prepare(async () => {
    if (importingMaterial) return;
    setImportingMaterial(true);
    setImportError(null);
    setImportProgress(null);
    try {
      const selected = await open({
        multiple: false,
        filters: [
          {
            name: t("import.fileFilterName"),
            extensions: ["pdf", "pptx", "docx", "epub", "md", "txt", "ppt", "doc"],
          },
        ],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked !== "string" || !picked.trim()) return;

      const mat = await api.materialImport(
        { path: picked.trim(), courseId: null, enableVision: false },
        (ev: ImportEvent) => {
          if (ev.type === "progress") {
            setImportProgress(
              t("import.progress", { stage: ev.stage, done: ev.done, total: ev.total }),
            );
          } else if (ev.type === "ready") {
            setImportedMaterial(ev.material);
          }
        },
      );
      setImportedMaterial(mat);
      await Promise.all([
        invalidateAfterMaterialOrCourseMutation(qc),
      ]);
    } catch (err) {
      setImportError(errorText(err));
    } finally {
      setImportingMaterial(false);
      setImportProgress(null);
    }
  });

  return (
    <div
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      data-testid="onboarding-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !isBusy) {
          void completeAndClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="onboarding-modal-title"
        data-testid="onboarding-modal"
        className="ks-glass-dense flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl border border-border"
      >
        <div className="flex items-start justify-between gap-3 border-b border-border px-6 py-4">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <BrandLogo size="sm" />
              <h2 id="onboarding-modal-title" className="text-base font-semibold text-foreground">
                {t("onboarding.title")}
              </h2>
              <span className="rounded-full bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary">
                {t("onboarding.stepIndicator", { current: step, total: 3 })}
              </span>
            </div>
            <p className="text-xs text-muted-foreground">{t("onboarding.subtitle")}</p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            data-testid="onboarding-close-btn"
            disabled={isBusy}
            aria-label={t("common.close")}
            onClick={() => void completeAndClose()}
          >
            <X className="size-4" />
          </Button>
        </div>

        {/* Step progress bar */}
        <div className="grid grid-cols-3 gap-1 border-b border-border bg-muted/30 px-6 py-2">
          {([1, 2, 3] as const).map((s) => (
            <div
              key={s}
              className={cn(
                "h-1.5 rounded-full transition-colors",
                s <= step ? "bg-primary" : "bg-muted",
              )}
            />
          ))}
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto p-6">
          {step === 1 && (
            <div className="space-y-4" data-testid="onboarding-step-1">
              <FirstLesson disabled={isBusy} onImport={() => { setDirectImport(true); setStep(3); }} />
              <div>
                <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
                  <Languages className="size-4 text-primary" />
                  {t("onboarding.step1Title")}
                </h3>
                <p className="mt-0.5 text-xs text-muted-foreground">{t("onboarding.step1Desc")}</p>
              </div>

              <div className="space-y-2">
                <Label>{t("settings.general.uiLang")}</Label>
                <div className="grid grid-cols-2 gap-2">
                  {SUPPORTED_LANGS.map((lang) => {
                    const active = settings?.uiLang === lang;
                    return (
                      <button
                        key={lang}
                        type="button"
                        data-testid={`onboarding-lang-${lang}`}
                        onClick={() => update({ uiLang: lang as Lang })}
                        className={cn(
                          "rounded-lg border px-3 py-2.5 text-left text-sm font-medium transition-colors",
                          active
                            ? "ks-glass-pill border-primary bg-primary/10 text-primary"
                            : "ks-glass-surface hover:bg-accent/55",
                        )}
                      >
                        {LANG_LABELS[lang]}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="space-y-2">
                <Label>{t("settings.general.theme")}</Label>
                <div className="grid grid-cols-3 gap-2">
                  {THEMES.map((th) => {
                    const active = settings?.theme === th;
                    return (
                      <button
                        key={th}
                        type="button"
                        data-testid={`onboarding-theme-${th}`}
                        onClick={() => update({ theme: th })}
                        className={cn(
                          "rounded-lg border px-3 py-2 text-center text-xs font-medium transition-colors",
                          active
                            ? "ks-glass-pill border-primary bg-primary/10 text-primary"
                            : "ks-glass-surface hover:bg-accent/55",
                        )}
                      >
                        {t(`settings.general.themes.${th}`)}
                      </button>
                    );
                  })}
                </div>
              </div>

              {renderOfflineModelsCard()}
            </div>
          )}

          {step === 2 && (
            <div className="space-y-4" data-testid="onboarding-step-2">
              <div>
                <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
                  <Wand2 className="size-4 text-primary" />
                  {t("onboarding.step2Title")}
                </h3>
                <p className="mt-0.5 text-xs text-muted-foreground">{t("onboarding.step2Desc")}</p>
              </div>

              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant={showPlan ? "default" : "outline"}
                  data-testid="onboarding-preset-chatgpt"
                  aria-pressed={showPlan}
                  onClick={() => setShowPlan(true)}
                >
                  ChatGPT
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={showPlan && connecting}
                  variant={!showPlan && preset === "deepseek" ? "default" : "outline"}
                  data-testid="onboarding-preset-deepseek"
                  onClick={() => selectPreset("deepseek")}
                >
                  {t("onboarding.presetDeepseek")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={showPlan && connecting}
                  variant={!showPlan && preset === "anthropic" ? "default" : "outline"}
                  data-testid="onboarding-preset-anthropic"
                  onClick={() => selectPreset("anthropic")}
                >
                  {t("settings.models.kinds.anthropic")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={showPlan && connecting}
                  variant={!showPlan && preset === "gemini" ? "default" : "outline"}
                  data-testid="onboarding-preset-gemini"
                  onClick={() => selectPreset("gemini")}
                >
                  {t("settings.models.kinds.gemini")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={showPlan && connecting}
                  variant={!showPlan && preset === "local" ? "default" : "outline"}
                  data-testid="onboarding-preset-local"
                  onClick={() => selectPreset("local")}
                >
                  {t("onboarding.presetLocal")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={showPlan && connecting}
                  variant={!showPlan && preset === "custom" ? "default" : "outline"}
                  data-testid="onboarding-preset-custom"
                  onClick={() => selectPreset("custom")}
                >
                  {t("onboarding.presetCustom")}
                </Button>
              </div>

              {showPlan ? (
                <ChatGptSettings accounts={(providersQuery.data ?? []).filter((p) => p.kind === "chatgpt")} />
              ) : (
                <>
                  <div className="grid gap-3 sm:grid-cols-2">
                    <div className="space-y-1">
                      <Label htmlFor="onboarding-provider-name">{t("onboarding.providerName")}</Label>
                      <Input
                        id="onboarding-provider-name"
                        data-testid="onboarding-provider-name"
                        value={providerName}
                        onChange={(e) => {
                          setModelConfigDirty(true);
                          setProviderName(e.target.value);
                        }}
                      />
                    </div>
                    <div className="space-y-1">
                      <Label htmlFor="onboarding-model-id">{t("onboarding.modelId")}</Label>
                      <Input
                        id="onboarding-model-id"
                        data-testid="onboarding-model-id"
                        value={modelId}
                        onChange={(e) => {
                          setModelConfigDirty(true);
                          setModelId(e.target.value);
                        }}
                        placeholder={
                          preset === "custom" ? "gpt-4o" : ONBOARDING_PRESETS[preset].modelId
                        }
                      />
                    </div>
                  </div>

                  <div className="space-y-1">
                    <Label htmlFor="onboarding-base-url">{t("onboarding.baseUrl")}</Label>
                    <Input
                      id="onboarding-base-url"
                      data-testid="onboarding-base-url"
                      value={baseUrl}
                      onChange={(e) => {
                        setModelConfigDirty(true);
                        setBaseUrl(e.target.value);
                      }}
                      placeholder={
                        preset === "custom"
                          ? "https://api.example.com/v1"
                          : ONBOARDING_PRESETS[preset].baseUrl
                      }
                    />
                  </div>

                  <div className="space-y-1">
                    <Label htmlFor="onboarding-api-key">{t("onboarding.apiKey")}</Label>
                    <Input
                      id="onboarding-api-key"
                      type="password"
                      data-testid="onboarding-api-key"
                      value={apiKey}
                      onChange={(e) => {
                        setModelConfigDirty(true);
                        setApiKey(e.target.value);
                      }}
                      placeholder={
                        preset === "local"
                          ? t("onboarding.apiKeyLocalPlaceholder")
                          : t("onboarding.apiKeyPlaceholder")
                      }
                    />
                  </div>

                  <div className="flex items-center gap-2">
                    <Button
                      type="button"
                      size="sm"
                      data-testid="onboarding-test-save-btn"
                      disabled={testingModel}
                      onClick={() => void handleSaveAndTestModel()}
                    >
                      {testingModel && <Loader2 className="size-3.5 animate-spin" />}
                      {testingModel ? t("onboarding.testing") : t("onboarding.testAndSave")}
                    </Button>
                  </div>

                  {modelSuccess && (
                    <div
                      role="status"
                      data-testid="onboarding-test-success"
                      className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
                    >
                      <CheckCircle2 className="size-4 shrink-0" />
                      <span>{modelSuccess}</span>
                    </div>
                  )}

                  {modelError && (
                    <div
                      role="alert"
                      data-testid="onboarding-error"
                      className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
                    >
                      {modelError}
                    </div>
                  )}
                </>
              )}
            </div>
          )}

          {step === 3 && (
            <div className="space-y-4" data-testid="onboarding-step-3">
              <div>
                <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
                  <FileUp className="size-4 text-primary" />
                  {t("onboarding.step3Title")}
                </h3>
                <p className="mt-0.5 text-xs text-muted-foreground">{t("onboarding.step3Desc")}</p>
              </div>

              <div className="rounded-lg border border-dashed border-border bg-muted/20 p-5 text-center">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid="onboarding-import-btn"
                  disabled={importingMaterial}
                  onClick={() => void handleImportFirstMaterial()}
                >
                  {importingMaterial ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <FileUp className="size-4" />
                  )}
                  {importingMaterial ? t("import.importing") : t("onboarding.importMaterial")}
                </Button>
                {importProgress && (
                  <p className="mt-2 text-xs text-muted-foreground">{importProgress}</p>
                )}
              </div>

              {importedMaterial && (
                <div
                  role="status"
                  data-testid="onboarding-import-success"
                  className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
                >
                  <CheckCircle2 className="size-4 shrink-0" />
                  <span>{t("onboarding.importSuccess", { title: importedMaterial.title })}</span>
                </div>
              )}

              {importError && (
                <div
                  role="alert"
                  data-testid="onboarding-import-error"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
                >
                  {importError}
                </div>
              )}

              {renderOfflineModelsCard()}
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border bg-muted/20 px-6 py-3">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="onboarding-skip-btn"
            disabled={isBusy}
            onClick={() => void completeAndClose()}
          >
            {t("onboarding.skipAll")}
          </Button>

          <div className="flex items-center gap-2">
            {step > 1 && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="onboarding-prev-btn"
                disabled={isBusy}
                onClick={() => setStep((s) => (s === 3 && !directImport ? 2 : 1))}
              >
                {t("onboarding.prev")}
              </Button>
            )}

            {step === 1 && (
              <Button
                type="button"
                size="sm"
                data-testid="onboarding-next-btn"
                disabled={isBusy}
                onClick={() => { setDirectImport(false); setStep(2); }}
              >
                {t("onboarding.next")}
              </Button>
            )}

            {step === 2 && (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="onboarding-skip-model-btn"
                  disabled={isBusy}
                  onClick={() => setStep(3)}
                >
                  {t("onboarding.skipModel")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  data-testid="onboarding-next-btn"
                  disabled={isBusy}
                  onClick={() => void handleStep2Next()}
                >
                  {t("onboarding.next")}
                </Button>
              </>
            )}

            {step === 3 && (
              <Button
                type="button"
                size="sm"
                data-testid="onboarding-finish-btn"
                disabled={isBusy}
                onClick={async () => {
                  await completeAndClose();
                  if (importedMaterial?.parseStatus === "ready") {
                    void navigate(`/reader/${encodeURIComponent(importedMaterial.id)}`);
                  }
                }}
              >
                {finishing && <Loader2 className="size-3.5 animate-spin" />}
                {importedMaterial?.parseStatus === "ready" ? t("onboarding.lesson.open")
                  : importedMaterial ? t("onboarding.finish") : t("onboarding.skipAndFinish")}
              </Button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
