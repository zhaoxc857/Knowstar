import { useRef, useState, type KeyboardEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { Bot, Eraser, Send, Square, User } from "lucide-react";
import { PageHeader } from "@/components/common";
import { Markdown } from "@/components/Markdown";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Select, Textarea } from "@/components/ui/form";
import { useSettings } from "@/app/useSettings";
import { useErrorText } from "@/lib/errors";
import { api, type ChatMessage, type ModelRole, type Usage } from "@/lib/ipc";

interface Turn extends ChatMessage {
  reasoning?: string;
  error?: string;
}

const ROLES: ModelRole[] = ["main", "reasoner", "vision"];

export function PlaygroundPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { settings } = useSettings();
  const [role, setRole] = useState<ModelRole>("main");
  const [turns, setTurns] = useState<Turn[]>([]);
  const [input, setInput] = useState("");
  const [usage, setUsage] = useState<Usage | null>(null);
  const [streamId, setStreamId] = useState<string | null>(null);
  const busy = useRef(false);

  const modelRef = settings?.roles[role];

  const patchLast = (fn: (turn: Turn) => Turn) =>
    setTurns((prev) => [...prev.slice(0, -1), fn(prev[prev.length - 1])]);

  async function send() {
    const text = input.trim();
    if (!text || busy.current || !modelRef) return;
    busy.current = true;
    const history: ChatMessage[] = [...turns.filter((x) => !x.error), { role: "user" as const, content: text }].map(
      ({ role, content }) => ({ role, content }),
    );
    setTurns((prev) => [...prev, { role: "user", content: text }, { role: "assistant", content: "" }]);
    setInput("");
    setUsage(null);
    try {
      const id = await api.chatStart(role, history, (e) => {
        switch (e.type) {
          case "delta":
            patchLast((x) => ({ ...x, content: x.content + e.content }));
            break;
          case "reasoning":
            patchLast((x) => ({ ...x, reasoning: (x.reasoning ?? "") + e.content }));
            break;
          case "done":
            setUsage(e.usage);
            setStreamId(null);
            busy.current = false;
            void qc.invalidateQueries({ queryKey: ["usageSummary"] });
            void qc.invalidateQueries({ queryKey: ["providerBalance"] });
            break;
          case "error":
            patchLast((x) => ({ ...x, error: errorText(e) }));
            setStreamId(null);
            busy.current = false;
            break;
        }
      });
      setStreamId(id);
    } catch (err) {
      patchLast((x) => ({ ...x, error: errorText(err) }));
      busy.current = false;
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void send();
    }
  }

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col">
      <PageHeader
        title={t("playground.title")}
        description={t("playground.desc")}
        actions={
          <div className="flex items-center gap-2">
            <span className="text-sm text-muted-foreground">{t("playground.role")}</span>
            <Select className="w-40" value={role} onChange={(e) => setRole(e.target.value as ModelRole)}>
              {ROLES.map((r) => (
                <option key={r} value={r}>
                  {t(`settings.models.role.${r}`)}
                </option>
              ))}
            </Select>
            <Button variant="outline" size="icon" title={t("playground.clear")} onClick={() => setTurns([])}>
              <Eraser />
            </Button>
          </div>
        }
      />

      <Card className="flex-1 overflow-y-auto p-4">
        {!modelRef ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-sm text-muted-foreground">
            {t("playground.noModel")}
            <Link to="/settings?tab=models" className={buttonVariants({ variant: "outline", size: "sm" })}>
              {t("playground.goSettings")}
            </Link>
          </div>
        ) : (
          <div className="flex flex-col gap-4">
            {turns.map((turn, i) => (
              <div key={i} className="flex gap-3">
                <div className="mt-1 shrink-0 rounded-full bg-muted p-1.5">
                  {turn.role === "user" ? <User className="size-4" /> : <Bot className="size-4 text-primary" />}
                </div>
                <div className="min-w-0 flex-1">
                  {turn.reasoning && (
                    <details className="mb-2 rounded-md bg-muted/60 p-2 text-xs text-muted-foreground" open={!turn.content}>
                      <summary className="cursor-pointer">{t("playground.reasoning")}</summary>
                      <div className="mt-1 whitespace-pre-wrap">{turn.reasoning}</div>
                    </details>
                  )}
                  {turn.role === "user" ? (
                    <div className="whitespace-pre-wrap text-sm">{turn.content}</div>
                  ) : (
                    <Markdown>{turn.content || (turn.error ? "" : "…")}</Markdown>
                  )}
                  {turn.error && <div className="mt-1 text-sm text-destructive">{turn.error}</div>}
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      <div className="mt-3 flex items-end gap-2">
        <Textarea
          rows={3}
          value={input}
          disabled={!modelRef}
          placeholder={t("playground.placeholder")}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={onKeyDown}
        />
        {streamId ? (
          <Button variant="destructive" onClick={() => api.chatCancel(streamId)}>
            <Square /> {t("common.stop")}
          </Button>
        ) : (
          <Button disabled={!modelRef || !input.trim()} onClick={() => void send()}>
            <Send /> {t("common.send")}
          </Button>
        )}
      </div>
      <div className="mt-1 h-4 text-xs text-muted-foreground">
        {modelRef && `${modelRef.model}`}
        {usage && ` · ${t("playground.usage", { prompt: usage.promptTokens, completion: usage.completionTokens })}`}
      </div>
    </div>
  );
}
