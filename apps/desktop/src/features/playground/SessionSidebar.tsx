import { useState } from "react";
import { Brain, Search, Sparkles, SquarePen, Stethoscope, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { TutorSessionRename } from "@/features/tutor/TutorSessionRename";
import type { LearningAgentId } from "@/lib/agentIpc";
import type { TutorSession } from "@/lib/ipc";
import { cn } from "@/lib/utils";

const COACH_LAUNCHERS: ReadonlyArray<{
  id: LearningAgentId;
  titleKey: `playground.coaches.${"socraticTitle" | "feynmanTitle" | "diagnosticianTitle"}`;
  hintKey: `playground.coaches.${"socraticHint" | "feynmanHint" | "diagnosticianHint"}`;
  icon: typeof Sparkles;
}> = [
  {
    id: "socratic-coach",
    titleKey: "playground.coaches.socraticTitle",
    hintKey: "playground.coaches.socraticHint",
    icon: Sparkles,
  },
  {
    id: "feynman-examiner",
    titleKey: "playground.coaches.feynmanTitle",
    hintKey: "playground.coaches.feynmanHint",
    icon: Brain,
  },
  {
    id: "misconception-diagnostician",
    titleKey: "playground.coaches.diagnosticianTitle",
    hintKey: "playground.coaches.diagnosticianHint",
    icon: Stethoscope,
  },
] as const;

interface SessionSidebarProps {
  sessions: TutorSession[];
  activeId: string | null;
  streaming: boolean;
  onSelect: (id: string | null) => void;
  onDelete: (session: TutorSession) => void;
  onCoach: (id: LearningAgentId) => void;
  onDismiss?: () => void;
}

export function SessionSidebar({
  sessions, activeId, streaming, onSelect, onDelete, onCoach, onDismiss,
}: SessionSidebarProps) {
  const { t } = useTranslation();
  const [filter, setFilter] = useState("");
  const needle = filter.trim().toLowerCase();
  const visible = needle ? sessions.filter(s => s.title.toLowerCase().includes(needle)) : sessions;

  return (
    <aside
      aria-label={t("playground.sessionsTitle")}
      className={cn(
        "flex w-56 max-w-[90%] shrink-0 flex-col gap-1 overflow-y-auto border-r border-border/60 px-2.5 py-3 @min-[980px]/chat:w-64",
        onDismiss ? "absolute inset-y-0 left-0 z-20 bg-sidebar shadow-xl" : "bg-sidebar/80",
      )}
      onKeyDown={e => {
        if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
        e.stopPropagation();
        if (filter) setFilter("");
        else onDismiss?.();
      }}
    >
      <div className="flex items-center">
        <Button
          type="button"
          variant="ghost"
          data-testid="playground-new-session-btn"
          className="flex-1 justify-start gap-2.5 px-2.5"
          onClick={() => { setFilter(""); onSelect(null); }}
        >
          <SquarePen />
          {t("playground.newSession")}
        </Button>
        {onDismiss && (
          <Button type="button" variant="ghost" size="icon" aria-label={t("common.close")} onClick={onDismiss}>
            <X />
          </Button>
        )}
      </div>
      <label className="flex h-9 shrink-0 items-center gap-2.5 rounded-lg px-2.5 text-muted-foreground hover:bg-foreground/5 focus-within:bg-foreground/5 focus-within:ring-1 focus-within:ring-ring">
        <Search className="size-4 shrink-0" />
        <input
          type="search"
          aria-label={t("playground.searchSessions")}
          className="min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground"
          placeholder={t("playground.searchSessions")}
          value={filter}
          onChange={e => setFilter(e.target.value)}
        />
      </label>
      <h2 className="mt-4 px-2.5 text-xs font-medium text-muted-foreground">{t("playground.sessionsTitle")}</h2>
      <div className="min-h-24 flex-1 space-y-0.5 overflow-y-auto py-1">
        {!visible.length && (
          <p className="ks-hint px-2.5 py-1 text-xs" role="status">
            {t(needle ? "playground.noMatch" : "playground.noSessions")}
          </p>
        )}
        {visible.map(s => {
          const active = s.id === activeId;
          return (
            <div
              key={s.id}
              data-testid={`playground-session-item-${s.id}`}
              className={cn("group flex items-center rounded-lg pr-1.5 transition-colors",
                active ? "bg-foreground/[0.085]" : "hover:bg-foreground/[0.045]")}
            >
              <button
                type="button"
                aria-current={active ? "true" : undefined}
                className="min-w-0 flex-1 rounded-lg py-2 pl-2.5 text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
                onClick={() => onSelect(s.id)}
                title={s.title}
              >
                <span className="block truncate text-sm">{s.title}</span>
                <span className="mt-0.5 block truncate text-xs text-muted-foreground">
                  {t(`playground.scopes.${s.scopeType}`)}
                </span>
              </button>
              <div className={cn("flex", !active && "pointer-fine:opacity-0 group-hover:opacity-100 group-focus-within:opacity-100")}>
                <TutorSessionRename session={s} />
                <Button
                  type="button"
                  variant="destructiveGhost"
                  size="icon"
                  className="size-7"
                  aria-label={t("common.delete")}
                  disabled={active && streaming}
                  title={t("common.delete")}
                  data-testid={`playground-delete-session-${s.id}`}
                  onClick={() => onDelete(s)}
                >
                  <Trash2 />
                </Button>
              </div>
            </div>
          );
        })}
      </div>
      <div data-testid="playground-coaches-strip" className="pt-3">
        <h2 className="mb-1.5 px-2.5 text-xs font-medium text-muted-foreground">{t("playground.coaches.title")}</h2>
        {COACH_LAUNCHERS.map(coach => (
          <Button
            variant="ghost"
            key={coach.id}
            type="button"
            data-testid={`playground-coach-${coach.id}`}
            title={t(coach.hintKey)}
            onClick={() => onCoach(coach.id)}
            className="w-full justify-start gap-2.5 px-2.5 font-normal"
          >
            <coach.icon className="text-muted-foreground" />
            {t(coach.titleKey)}
          </Button>
        ))}
      </div>
    </aside>
  );
}
