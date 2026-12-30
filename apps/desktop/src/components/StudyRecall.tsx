import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Brain, X } from "lucide-react";
import { Button } from "./ui/button";
import { DocExcerpt } from "./DocExcerpt";

export interface RecallTopic {
  label: string;
  element: HTMLElement;
  explanation: HTMLElement;
}

// Only a direct prose sibling can be a cue's reference. Never extract text
// from an exercise, answer, citation widget, code block or nested example.
export function firstExplanation(heading: HTMLElement): HTMLElement | undefined {
  for (let el = heading.nextElementSibling; el; el = el.nextElementSibling) {
    if (!el.matches("p")) return;
    if (el.querySelector("input, button, a, img, [data-study-question]")) return;
    const text = el.textContent?.trim();
    if (!text) continue;
    if (/^(本页讲解未通过内容检查|Explanation unavailable for this page\.)/.test(text)) return;
    const lead = el.querySelector(":scope > strong:first-child")?.textContent;
    if (lead && ["适用条件", "Condition", "AI 补充", "AI supplement"].includes(lead)) continue;
    if (el instanceof HTMLElement) return el;
  }
}

export function readableText(element: HTMLElement) {
  const copy = element.cloneNode(true) as HTMLElement;
  copy.querySelectorAll("button, [role=tooltip]").forEach(node => node.remove());
  const formulas = copy.querySelectorAll(".katex");
  for (const formula of formulas) {
    const tex = formula.querySelector("annotation")?.textContent;
    if (tex) formula.replaceWith("$" + tex + "$");
    else formula.querySelector(".katex-mathml")?.remove();
  }
  return { label: copy.textContent?.trim().replace(/\s+/g, " ") ?? "", math: formulas.length > 0 };
}

export function StudyRecall({ topics, onLocate }: {
  topics: RecallTopic[];
  onLocate: (topic: RecallTopic) => void;
}) {
  const { t } = useTranslation();
  const [queue, setQueue] = useState<RecallTopic[] | null>(null);
  const [shown, setShown] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const open = queue !== null;
  useEffect(() => {
    if (!open || !dialog.current) return;
    const node = dialog.current;
    node.showModal?.();
    return () => node.close?.();
  }, [open]);

  function advance(repeat: boolean) {
    setShown(false);
    setQueue(old => old?.length ? [...old.slice(1), ...(repeat ? [old[0]] : [])] : old);
  }
  const topic = queue?.[0];
  return (
    <>
      <Button size="sm" type="button" variant="ghost" data-testid="recall-open"
        title={t("artifacts.recall.open")} onClick={() => { setShown(false); setQueue(topics); }}>
        <Brain aria-hidden /><span className="@max-[520px]/study:sr-only">{t("artifacts.recall.open")}</span>
      </Button>
      {queue && (
        <dialog ref={dialog} data-testid="recall-session" aria-label={t("artifacts.recall.open")}
          className="m-auto max-h-[85vh] w-[min(30rem,90vw)] overflow-y-auto rounded-2xl border bg-background p-5 text-foreground shadow-xl backdrop:bg-black/45"
          onCancel={() => setQueue(null)}>
          <div className="mb-4 flex items-center justify-between">
            <span className="text-xs text-muted-foreground">{t("artifacts.recall.known")} · {topics.length - queue.length} / {topics.length}</span>
            <Button type="button" variant="ghost" size="icon" data-testid="recall-close"
              aria-label={t("common.close")} onClick={() => setQueue(null)}><X /></Button>
          </div>
          <div aria-live="polite" className="space-y-3 text-sm leading-relaxed [overflow-wrap:anywhere]">
            {!topic ? <p>{t("artifacts.recall.finished")}</p> : (
              <>
                <h3 className="text-lg font-semibold"><DocExcerpt text={topic.label} /></h3>
                {shown ? (
                  <>
                    <p className="text-xs text-muted-foreground">{t("artifacts.recall.excerpt")}</p>
                    <div className="max-h-[36vh] overflow-auto rounded-lg bg-muted p-3">
                      <DocExcerpt text={readableText(topic.explanation).label} />
                    </div>
                    <div className="flex flex-wrap gap-2">
                      <Button type="button" size="sm" data-testid="recall-known" onClick={() => advance(false)}>{t("artifacts.recall.known")}</Button>
                      <Button type="button" size="sm" variant="outline" data-testid="recall-again" onClick={() => advance(true)}>{t("artifacts.recall.again")}</Button>
                      <Button type="button" size="sm" variant="ghost" onClick={() => {
                        dialog.current?.close?.();
                        setQueue(null);
                        onLocate(topic);
                      }}>{t("artifacts.recall.locate")}</Button>
                    </div>
                  </>
                ) : (
                  <>
                    <p>{t("artifacts.recall.cue")}</p>
                    <Button type="button" size="sm" data-testid="recall-show" onClick={() => setShown(true)}>{t("artifacts.recall.show")}</Button>
                  </>
                )}
              </>
            )}
          </div>
        </dialog>
      )}
    </>
  );
}
