import type { ReactNode } from "react";
import { Check, ChevronDown, Loader2, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { cn } from "@/lib/utils";

const GOAL_PRESETS = [
  { key: "comprehensive", hintKey: "review.studyGuide.presets.comprehensiveHint" },
  { key: "cram", hintKey: "review.studyGuide.presets.cramHint" },
  { key: "deepFormula", hintKey: "review.studyGuide.presets.deepFormulaHint" },
  { key: "obsidian", hintKey: "review.studyGuide.presets.obsidianHint" },
] as const;

export function ReviewGoal({ goalHint, onChange }: {
  goalHint: string;
  onChange: (hint: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      <Label htmlFor="review-doc-goal-input">{t("review.studyGuide.goalLabel")}</Label>
      <div className="flex flex-wrap gap-1.5">
        {GOAL_PRESETS.map((preset) => {
          const presetHint = t(preset.hintKey);
          const isPresetActive = goalHint.trim() === presetHint;
          return (
            <button
              key={preset.key}
              type="button"
              data-testid={`review-goal-preset-${preset.key}`}
              onClick={() => {
                onChange(isPresetActive ? "" : presetHint);
              }}
              className={cn(
                "rounded-full border px-2.5 py-1 text-xs font-medium transition-colors",
                isPresetActive
                  ? "ks-glass-pill border-primary bg-primary/12 text-primary"
                  : "ks-glass-surface text-muted-foreground hover:border-primary/40 hover:text-foreground",
              )}
            >
              {t(`review.studyGuide.presets.${preset.key}`)}
            </button>
          );
        })}
      </div>
      <Input
        id="review-doc-goal-input"
        data-testid="review-doc-goal-input"
        value={goalHint}
        onChange={(e) => {
          onChange(e.target.value);
        }}
        placeholder={t("review.studyGuide.goalPlaceholder")}
      />
    </div>
  );
}

export function ReviewDetail<T extends string>({ detailTier, detailValues, onChange }: {
  detailTier: T;
  detailValues: readonly T[];
  onChange: (tier: T) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      <Label>{t("generate.detailLabel")}</Label>
      <div className="inline-flex w-full rounded-md border border-border bg-muted/40 p-1">
        {detailValues.map((tier) => (
          <button
            key={tier}
            type="button"
            data-testid={`review-detail-tier-${tier}`}
            aria-pressed={detailTier === tier}
            onClick={() => {
              onChange(tier);
            }}
            className={cn(
              "flex-1 rounded px-2.5 py-1.5 text-xs font-medium transition-colors",
              detailTier === tier
                ? "ks-glass-pill border text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {t(`generate.detailTiers.${tier}`, { defaultValue: tier })}
          </button>
        ))}
      </div>
    </div>
  );
}

export function ReviewLanguage({ outLang, onChange }: {
  outLang: string;
  onChange: (language: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      <Label htmlFor="review-doc-out-lang">{t("generate.outLangLabel")}</Label>
      <Select
        id="review-doc-out-lang"
        value={outLang}
        onChange={(e) => onChange(e.target.value)}
      >
        <option value="@ui">{t("generate.outLangFollowUi")}</option>
        <option value="zh-CN">中文 (zh-CN)</option>
        <option value="en-US">English (en-US)</option>
      </Select>
    </div>
  );
}

export function ReviewCustomization({ customTitle, customPrompt, setCustomTitle, setCustomPrompt }: {
  customTitle: string;
  customPrompt: string;
  setCustomTitle: (value: string) => void;
  setCustomPrompt: (value: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <details className="group/custom rounded-xl border bg-muted/15">
      <summary className="flex cursor-pointer list-none items-center gap-2 rounded-xl px-3 py-2.5 text-sm font-medium hover:bg-muted/40">
        {t("review.customDocument")}
        {(customTitle.trim() || customPrompt.trim()) && (
          <Check className="size-4 text-primary" />
        )}
        <ChevronDown className="ml-auto size-4 group-open/custom:rotate-180" />
      </summary>
      <div className="grid gap-3 p-3 pt-1 @min-[640px]/review-form:grid-cols-2">
        <div className="space-y-1.5">
          <Label htmlFor="review-doc-title">{t("review.studyGuide.titleLabel")}</Label>
          <Input
            id="review-doc-title"
            value={customTitle}
            onChange={(e) => setCustomTitle(e.target.value)}
            placeholder={t("review.studyGuide.titlePlaceholder")}
          />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="review-doc-extra-prompt">{t("generate.customPromptLabel")}</Label>
          <Textarea
            id="review-doc-extra-prompt"
            rows={2}
            value={customPrompt}
            onChange={(e) => setCustomPrompt(e.target.value)}
            placeholder={t("generate.customPromptPlaceholder")}
          />
        </div>
      </div>
    </details>
  );
}

export function ReviewFooter({ layout, onCancel, onSubmit, canStart, starting, busy, append, children }: {
  layout: "modal" | "inline";
  onCancel?: () => void;
  onSubmit: () => void;
  canStart: boolean;
  starting: boolean;
  busy: boolean;
  append?: boolean;
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div
      className={cn(
        "flex flex-wrap items-center justify-end gap-2",
        layout === "modal" ? "border-t px-5 py-3" : "border-t border-border/70 pt-4",
      )}
    >
      {children}
      {onCancel && (
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={onCancel}
        >
          {t("common.cancel")}
        </Button>
      )}
      <Button
        type="button"
        size="sm"
        data-testid="review-doc-start-btn"
        disabled={!canStart}
        onClick={onSubmit}
      >
        {starting ? (
          <>
            <Loader2 className="size-4 animate-spin" />
            {t("review.studyGuide.starting")}
          </>
        ) : (
          <>
            <Sparkles className="size-4" />
            {t(append ? "review.v1.appendPersonal" : "review.studyGuide.startAction")}
          </>
        )}
      </Button>
    </div>
  );
}
