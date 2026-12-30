import { useState } from "react";
import { useTranslation } from "react-i18next";
import { BookOpen, FileUp } from "lucide-react";
import { Button } from "@/components/ui/button";

export function FirstLesson({ onImport, disabled }: { onImport: () => void; disabled: boolean }) {
  const { t } = useTranslation();
  const [stage, setStage] = useState<"intro" | "first" | "second">("intro");
  const [answer, setAnswer] = useState<number | null>(null);
  const correct = answer === (stage === "first" ? 1 : 0);

  return (
    <section className="space-y-3 rounded-xl border border-primary/20 bg-primary/5 p-4">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <BookOpen className="size-4 text-primary" />
        {t("onboarding.lesson.title")}
      </h3>
      {stage === "intro" ? (
        <p className="text-xs text-muted-foreground">{t("onboarding.lesson.intro")}</p>
      ) : (
        <fieldset className="space-y-2" disabled={disabled}>
          <legend className="text-sm leading-relaxed" aria-live="polite">
            {t("onboarding.lesson.facts")} <strong>{t(`onboarding.lesson.${stage}`)}</strong>
          </legend>
          <div className="grid grid-cols-3 gap-2">
            {["60%", "30%", "12%"].map((value, index) => (
              <Button key={value} size="sm" variant={answer === index ? "default" : "outline"}
                aria-pressed={answer === index} type="button" data-testid={`onboarding-answer-${index}`}
                onClick={() => setAnswer(index)}>{value}</Button>
            ))}
          </div>
          {answer !== null && (
            <p role="status" className="text-[13px] leading-relaxed">
              {t(`onboarding.lesson.${stage}${correct ? "Right" : "Hint"}`)}
            </p>
          )}
        </fieldset>
      )}
      <div className="flex flex-wrap gap-2">
        {stage === "intro" && (
          <Button type="button" size="sm" disabled={disabled} data-testid="onboarding-try"
            onClick={() => setStage("first")}>{t("onboarding.lesson.try")}</Button>
        )}
        {stage === "first" && correct && (
          <Button type="button" size="sm" disabled={disabled} data-testid="onboarding-transfer"
            onClick={() => { setStage("second"); setAnswer(null); }}>{t("onboarding.lesson.transfer")}</Button>
        )}
        <Button type="button" size="sm" variant={stage === "second" && correct ? "default" : "outline"}
          data-testid="onboarding-own" disabled={disabled} onClick={onImport}>
          <FileUp className="size-4" />{t("onboarding.lesson.own")}
        </Button>
      </div>
    </section>
  );
}
