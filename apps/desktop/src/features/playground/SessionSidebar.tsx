import { useState } from "react";
import { Search, SquarePen, Trash2, X } from "lucide-react";
import { COACH_LAUNCHERS } from "@/features/tutor/tutorCommands";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/form";
import { TutorSessionRename } from "@/features/tutor/TutorSessionRename";
import type { LearningAgentId } from "@/lib/agentIpc";
import type { TutorSession } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface SessionSidebarProps {
  sessions: TutorSession[];
  agentSessions: string[];
  activeId: string | null;
  streaming: boolean;
  onSelect: (id: string | null) => void;
  onDelete: (session: TutorSession) => void;
  onCoach: (id: LearningAgentId) => void;
  onDismiss?: () => void;
}

export function SessionSidebar({
  sessions, agentSessions, activeId, streaming, onSelect, onDelete, onCoach, onDismiss,
}: SessionSidebarProps) {
  const { t } = useTranslation();
  const [filter, setFilter] = useState("");
  const [mode, setMode] = useState("");
  const [scope, setScope] = useState("");
  const needle = filter.trim().toLowerCase();
  const agents = new Set(agentSessions);
  const visible = sessions.filter(s => (!needle || s.title.toLowerCase().includes(needle))
    && (!mode || agents.has(s.id) === (mode === "agent")) && (!scope || s.scopeType === scope));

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
      {(agents.size > 0 || mode || scope) && (
        <div className="flex gap-1 px-2 text-xs text-muted-foreground">
          <Select variant="inline" aria-label={t("workspaceAgent.mode")} className="min-w-0 flex-1 rounded-lg bg-muted/60 p-1.5"
            value={mode} onChange={event => setMode(event.target.value)}>
            <option value="">{t("workspaceAgent.anyMode")}</option>
            <option value="qa">{t("workspaceAgent.qa")}</option>
            <option value="agent">Agent</option>
          </Select>
          <Select variant="inline" aria-label={t("workspaceAgent.filterScope")} className="min-w-0 flex-1 rounded-lg bg-muted/60 p-1.5"
            value={scope} onChange={event => setScope(event.target.value)}>
            <option value="">{t("workspaceAgent.anyScope")}</option>
            {[...new Set(sessions.map(s => s.scopeType))].map(kind =>
              <option key={kind} value={kind}>{t("playground.scopes." + kind)}</option>)}
          </Select>
        </div>
      )}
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
                  {agents.has(s.id) && <span className="ml-2 text-primary-text">Agent</span>}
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
            className="h-auto min-h-9 w-full justify-start gap-2.5 px-2.5 text-left font-normal whitespace-normal"
          >
            <coach.icon className="text-muted-foreground" />
            <span className="min-w-0 [overflow-wrap:anywhere]">{t(coach.titleKey)}</span>
          </Button>
        ))}
      </div>
    </aside>
  );
}
