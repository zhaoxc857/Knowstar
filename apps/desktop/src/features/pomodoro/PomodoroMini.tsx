import { Coffee, GripVertical, Pause, Play, RotateCcw, Timer, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  resetPomodoro,
  selectPomodoroPhase,
  SHORT_BREAK_MINUTES,
  startPausePomodoro,
  usePomodoroCountdown,
  type LivePomodoroCountdown,
} from "@/stores/uiStyleStore";
import { hidePomodoroWindow } from "./pomodoroWindow";

const buttonStyle =
  "inline-flex shrink-0 items-center justify-center rounded-full transition-colors enabled:cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring";

interface PomodoroControlsProps {
  timer: LivePomodoroCountdown;
  compact?: boolean;
  onStartFocus?: () => void;
}

/** Both windows operate the same deadline. Opening the mini is a gesture on the
 * home card, never an effect of mounting, resuming or receiving a storage event. */
export function PomodoroControls({ timer, compact, onStartFocus }: PomodoroControlsProps) {
  const { t } = useTranslation();
  const { pomodoro, isRunning, formattedClock, nextPhase, progressPct } = timer;
  const paused = pomodoro.status === "paused";
  const finished = pomodoro.status === "completed";
  const startBreak = !isRunning && !paused && nextPhase === "break";
  const actionLabel = isRunning
    ? t("home.bento.pomodoroPause")
    : paused
      ? t("home.bento.pomodoroResume")
      : startBreak
        ? t("home.bento.pomodoroBreakStart")
        : t("home.bento.pomodoroStart");
  const ActionIcon = isRunning ? Pause : startBreak ? Coffee : Play;
  const prefix = compact ? "pomodoro-mini" : "pomodoro";

  function toggle() {
    const next = startPausePomodoro().pomodoro;
    if (!paused && !isRunning && next.phase === "focus" && next.status === "running") {
      onStartFocus?.();
    }
  }

  return (
    <>
      <div
        data-tauri-drag-region={compact || undefined}
        className="flex min-w-0 items-center justify-between gap-2"
      >
        <div className="pointer-events-none flex min-w-0 items-center gap-2">
          <span
            role="timer"
            aria-label={pomodoro.phase === "focus" ? t("home.bento.pomodoroFocus") : t("home.bento.pomodoroBreak")}
            data-testid={`${prefix}-countdown`}
            className={cn(
              "font-semibold leading-none tracking-[-0.04em] text-foreground tabular-nums",
              compact ? "text-[36px]" : "text-[30px]",
            )}
          >
            {formattedClock}
          </span>
          {compact && (paused || finished) && (
            <span role="status" className="truncate text-[11px] font-medium text-primary">
              {paused ? t("home.bento.pomodoroPaused") : t("home.bento.pomodoroComplete")}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            data-testid={`${prefix}-start-pause-btn`}
            title={actionLabel}
            aria-label={actionLabel}
            onClick={toggle}
            className={cn(
              buttonStyle,
              "gap-1.5 bg-primary text-xs font-medium text-primary-foreground shadow-xs hover:bg-primary/90",
              compact ? "size-9" : "h-8 min-w-8 px-2.5 @max-[218px]/timer:px-0",
            )}
          >
            <ActionIcon aria-hidden="true" className={compact ? "size-4" : "size-3.5"} />
            {!compact && <span className="@max-[218px]/timer:sr-only">{actionLabel}</span>}
          </button>
          <button
            type="button"
            data-testid={`${prefix}-reset-btn`}
            aria-label={t("home.bento.pomodoroReset")}
            title={t("home.bento.pomodoroReset")}
            onClick={resetPomodoro}
            className={cn(buttonStyle, "size-8 border border-border/80 text-muted-foreground hover:bg-muted hover:text-foreground")}
          >
            <RotateCcw className="size-3.5" />
          </button>
        </div>
      </div>
      <div
        role="progressbar"
        aria-label={t("home.bento.pomodoroProgress")}
        aria-valuenow={Math.round(progressPct)}
        aria-valuetext={formattedClock}
        className="pointer-events-none h-1 shrink-0 overflow-hidden rounded-full bg-primary/15"
      >
        <div
          className={cn(
            "h-full rounded-full motion-safe:transition-[width] motion-safe:duration-300",
            pomodoro.phase === "break" ? "bg-emerald-500" : "bg-primary",
          )}
          style={{ width: `${progressPct}%` }}
        />
      </div>
    </>
  );
}

export function PomodoroMini() {
  const { t } = useTranslation();
  const timer = usePomodoroCountdown();
  const { pomodoro } = timer;
  const locked = timer.isRunning || pomodoro.status === "paused";

  return (
    <section
      data-tauri-drag-region
      data-testid="pomodoro-mini"
      aria-label={t("home.bento.pomodoroTitle")}
      className="relative flex h-full min-h-[104px] w-full cursor-grab select-none flex-col justify-between overflow-hidden rounded-2xl border border-primary/15 bg-background px-3.5 py-2.5 text-foreground active:cursor-grabbing"
    >
      <div
        aria-hidden="true"
        className={cn(
          "pointer-events-none absolute inset-0 bg-linear-to-br to-transparent to-75%",
          pomodoro.phase === "break" ? "from-emerald-500/10" : "from-primary/10",
        )}
      />
      <div data-tauri-drag-region className="relative flex items-center gap-1.5">
        <GripVertical className="pointer-events-none -ml-1 size-4 shrink-0 text-muted-foreground/60" aria-hidden="true" />
        <div
          className="flex min-w-0 items-center gap-0.5"
          role="group"
          aria-label={t("home.bento.pomodoroMode")}
          data-tauri-drag-region
        >
          {(["focus", "break"] as const).map((phase) => {
            const selected = pomodoro.phase === phase;
            const Icon = phase === "focus" ? Timer : Coffee;
            const minutes = phase === "focus" ? pomodoro.presetMinutes : SHORT_BREAK_MINUTES;
            return (
              <button
                key={phase}
                type="button"
                data-testid={`pomodoro-mini-${phase}`}
                aria-pressed={selected}
                disabled={locked}
                onClick={() => selectPomodoroPhase(phase)}
                className={cn(
                  buttonStyle,
                  "h-6 gap-1 px-2 text-[11px] font-medium enabled:cursor-pointer disabled:pointer-events-none",
                  selected
                    ? "bg-primary/10 text-primary"
                    : "text-muted-foreground enabled:hover:bg-muted enabled:hover:text-foreground",
                )}
              >
                <Icon className="size-3.5" aria-hidden="true" />
                {phase === "focus" ? t("home.bento.pomodoroFocus") : t("home.bento.pomodoroBreak")}
                <span className="tabular-nums">{minutes}m</span>
              </button>
            );
          })}
        </div>
        <button
          type="button"
          aria-label={t("home.bento.pomodoroHideMini")}
          title={t("home.bento.pomodoroHideMini")}
          data-testid="pomodoro-mini-hide"
          onClick={() => void hidePomodoroWindow()}
          className={cn(buttonStyle, "-mr-1 ml-auto size-6 cursor-pointer text-muted-foreground hover:bg-muted hover:text-foreground")}
        >
          <X className="size-4" />
        </button>
      </div>
      <PomodoroControls compact timer={timer} />
    </section>
  );
}
