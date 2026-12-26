import { useEffect, useState, type ReactNode } from "react";
import { Check, Copy, Pencil, RotateCcw, Undo2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { DisplayTutorTurn } from "./TutorChatPane";

export type TurnAction = "recall" | "resend" | "retry" | "regenerate";
export type RequestAction = (action: TurnAction, question: DisplayTutorTurn, text?: string) => void;

function Action({ label, children, onClick, disabled, showText }: {
  label: string;
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  showText?: boolean;
}) {
  return (
    <Button type="button" variant="ghost" size="sm" title={label} aria-label={label}
      className="h-7 gap-1 px-1.5 text-xs text-muted-foreground hover:text-foreground [&_svg]:size-3.5"
      disabled={disabled} onClick={onClick}>
      {children}{showText && label}
    </Button>
  );
}

export function TutorMessageActions({ turn, question, busy, canSend, request, edit, onCopyError }: {
  turn: DisplayTutorTurn;
  question?: DisplayTutorTurn;
  busy: boolean;
  canSend: boolean;
  request: RequestAction;
  edit: () => void;
  onCopyError: () => void;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1600);
    return () => window.clearTimeout(timer);
  }, [copied]);
  const isQuestion = turn.role === "user";
  const retry = !!question && (isQuestion || !!turn.error || !!question.finishReason);
  return (
    <div className="flex flex-wrap items-center gap-0.5">
      {turn.content && (
        <Action label={t(copied ? "tutor.actions.copied" : "tutor.actions.copy")} onClick={async () => {
          try {
            await navigator.clipboard.writeText(turn.content);
            setCopied(true);
          } catch {
            onCopyError();
          }
        }}>
          {copied ? <Check /> : <Copy />}
        </Action>
      )}
      {isQuestion && (
        <>
          <Action label={t("tutor.actions.edit")} onClick={edit} disabled={busy}><Pencil /></Action>
          <Action label={t("tutor.actions.recall")} onClick={() => request("recall", turn)}
            disabled={busy} showText={!!turn.finishReason}>
            <Undo2 />
          </Action>
        </>
      )}
      {question && (
        <Action label={t(retry ? "tutor.actions.retry" : "tutor.actions.regenerate")}
          disabled={busy || !canSend} showText={retry}
          onClick={() => request(retry ? "retry" : "regenerate", question)}>
          <RotateCcw />
        </Action>
      )}
    </div>
  );
}

export function TutorQuestionEditor({ turn, disabled, cancel, request }: {
  turn: DisplayTutorTurn;
  disabled: boolean;
  cancel: () => void;
  request: RequestAction;
}) {
  const { t } = useTranslation();
  const [value, setValue] = useState(turn.content);
  const send = () => {
    if (value.trim() && !disabled) request("resend", turn, value.trim());
  };
  return (
    <div className="ks-composer space-y-1.5 rounded-2xl border p-2.5">
      <textarea autoFocus rows={3} value={value} aria-label={t("tutor.actions.edit")}
        className="block max-h-[32vh] min-h-20 w-full resize-none bg-transparent px-1 text-[15px] leading-relaxed outline-none [field-sizing:content]"
        onChange={event => setValue(event.target.value)}
        onKeyDown={event => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.key === "Escape") {
            event.stopPropagation();
            cancel();
          } else if (event.key === "Enter" && !event.shiftKey) {
            event.preventDefault();
            send();
          }
        }} />
      <div className="flex justify-end gap-1.5">
        <Button type="button" variant="ghost" size="sm" onClick={cancel}>{t("common.cancel")}</Button>
        <Button type="button" size="sm" className="rounded-full bg-foreground text-background hover:bg-foreground/85" onClick={send} disabled={!value.trim() || disabled}>
          {t("tutor.actions.resend")}
        </Button>
      </div>
    </div>
  );
}
