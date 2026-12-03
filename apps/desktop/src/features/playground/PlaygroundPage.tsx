import { memo, useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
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
  id: string;
  reasoning?: string;
  error?: string;
}

const ROLES: ModelRole[] = ["main", "reasoner", "vision"];
const DELTA_FLUSH_MS = 50;

const TurnRow = memo(function TurnRow({ turn }: { turn: Turn }) {
  const { t } = useTranslation();
  return (
    <div className="flex gap-3">
      <div className="mt-1 shrink-0 self-start rounded-full bg-muted p-1.5">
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
  );
});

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
  const turnSeqRef = useRef(0);
  const streamEpochRef = useRef(0);
  const activeStreamIdRef = useRef<string | null>(null);
  const pendingContentRef = useRef("");
  const pendingReasoningRef = useRef("");
  const flushTimerRef = useRef<number | null>(null);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const bottomAnchorRef = useRef<HTMLDivElement | null>(null);
  const shouldAutoScrollRef = useRef(true);

  const modelRef = settings?.roles[role];

  const patchLast = useCallback((fn: (turn: Turn) => Turn) => {
    setTurns((prev) => (prev.length === 0 ? prev : [...prev.slice(0, -1), fn(prev[prev.length - 1])]));
  }, []);

  const clearPendingDeltas = useCallback(() => {
    if (flushTimerRef.current !== null) {
      window.clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    pendingContentRef.current = "";
    pendingReasoningRef.current = "";
  }, []);

  const flushPendingDeltas = useCallback(() => {
    if (flushTimerRef.current !== null) {
      window.clearTimeout(flushTimerRef.current);
      flushTimerRef.current = null;
    }
    const contentDelta = pendingContentRef.current;
    const reasoningDelta = pendingReasoningRef.current;
    if (!contentDelta && !reasoningDelta) return;
    pendingContentRef.current = "";
    pendingReasoningRef.current = "";
    patchLast((last) => ({
      ...last,
      content: contentDelta ? last.content + contentDelta : last.content,
      reasoning: reasoningDelta ? (last.reasoning ?? "") + reasoningDelta : last.reasoning,
    }));
  }, [patchLast]);

  const scheduleFlush = useCallback(() => {
    if (flushTimerRef.current !== null) return;
    flushTimerRef.current = window.setTimeout(() => {
      flushTimerRef.current = null;
      flushPendingDeltas();
    }, DELTA_FLUSH_MS);
  }, [flushPendingDeltas]);

  useEffect(() => {
    return () => {
      streamEpochRef.current += 1;
      clearPendingDeltas();
      const activeId = activeStreamIdRef.current;
      activeStreamIdRef.current = null;
      if (activeId) {
        void api.chatCancel(activeId).catch(() => {});
      }
    };
  }, [clearPendingDeltas]);

  useEffect(() => {
    if (turns.length === 0 || !shouldAutoScrollRef.current) return;
    bottomAnchorRef.current?.scrollIntoView?.({ block: "end" });
  }, [turns]);

  function handleScroll() {
    const el = scrollContainerRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    shouldAutoScrollRef.current = distance < 64;
  }

  function handleClear() {
    streamEpochRef.current += 1;
    clearPendingDeltas();
    const activeId = activeStreamIdRef.current ?? streamId;
    activeStreamIdRef.current = null;
    setStreamId(null);
    busy.current = false;
    setUsage(null);
    setTurns([]);
    if (activeId) {
      void api.chatCancel(activeId).catch(() => {});
    }
  }

  async function send() {
    const text = input.trim();
    if (!text || busy.current || !modelRef) return;
    busy.current = true;
    shouldAutoScrollRef.current = true;
    clearPendingDeltas();
    const epoch = streamEpochRef.current;
    const history: ChatMessage[] = [...turns.filter((x) => !x.error), { role: "user" as const, content: text }].map(
      ({ role, content }) => ({ role, content }),
    );
    const userTurnId = `turn-${++turnSeqRef.current}`;
    const assistantTurnId = `turn-${++turnSeqRef.current}`;
    setTurns((prev) => [
      ...prev,
      { id: userTurnId, role: "user", content: text },
      { id: assistantTurnId, role: "assistant", content: "" },
    ]);
    setInput("");
    setUsage(null);
    try {
      const id = await api.chatStart(role, history, (e) => {
        if (epoch !== streamEpochRef.current) return;
        switch (e.type) {
          case "delta":
            pendingContentRef.current += e.content;
            scheduleFlush();
            break;
          case "reasoning":
            pendingReasoningRef.current += e.content;
            scheduleFlush();
            break;
          case "done":
            flushPendingDeltas();
            setUsage(e.usage);
            activeStreamIdRef.current = null;
            setStreamId(null);
            busy.current = false;
            void qc.invalidateQueries({ queryKey: ["usageSummary"] });
            void qc.invalidateQueries({ queryKey: ["providerBalance"] });
            break;
          case "error":
            flushPendingDeltas();
            patchLast((x) => ({ ...x, error: errorText(e) }));
            activeStreamIdRef.current = null;
            setStreamId(null);
            busy.current = false;
            break;
        }
      });
      if (epoch !== streamEpochRef.current) {
        void api.chatCancel(id).catch(() => {});
        return;
      }
      if (busy.current) {
        activeStreamIdRef.current = id;
        setStreamId(id);
      }
    } catch (err) {
      if (epoch !== streamEpochRef.current) return;
      clearPendingDeltas();
      patchLast((x) => ({ ...x, error: errorText(err) }));
      activeStreamIdRef.current = null;
      setStreamId(null);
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
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm text-muted-foreground">{t("playground.role")}</span>
            <Select className="w-40" value={role} onChange={(e) => setRole(e.target.value as ModelRole)}>
              {ROLES.map((r) => (
                <option key={r} value={r}>
                  {t(`settings.models.role.${r}`)}
                </option>
              ))}
            </Select>
            <Button variant="outline" size="icon" title={t("playground.clear")} onClick={handleClear}>
              <Eraser />
            </Button>
          </div>
        }
      />

      <Card className="flex-1 overflow-hidden">
        <div ref={scrollContainerRef} onScroll={handleScroll} className="h-full overflow-y-auto p-4">
          {!modelRef ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-sm text-muted-foreground">
              {t("playground.noModel")}
              <Link to="/settings?tab=models" className={buttonVariants({ variant: "outline", size: "sm" })}>
                {t("playground.goSettings")}
              </Link>
            </div>
          ) : (
            <div className="flex flex-col gap-4">
              {turns.map((turn) => (
                <TurnRow key={turn.id} turn={turn} />
              ))}
              <div ref={bottomAnchorRef} />
            </div>
          )}
        </div>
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
          <Button variant="destructive" onClick={() => void api.chatCancel(streamId).catch(() => {})}>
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
