import type { StudyPulse, StudySettings } from "@/lib/profileIpc";
import type { PomodoroState } from "@/stores/uiStyleStore";

export interface StudyArea {
  key: string;
  kind: "read" | "note" | "tutor" | "practice" | "review" | "focus";
  entityId?: string | null;
  courseId?: string | null;
  materialId?: string | null;
}

type Session = StudyArea & {
  id: string;
  generation: number;
  running: boolean;
  confirmed: boolean;
  active: boolean;
};
export type StudyStatusValue = "hidden" | "running" | "paused" | "error";

const CHECKPOINT = 20_000;

/**
 * One recorder per webview. Time is never sent by this client. The backend
 * checks the owner, generation, monotonic time, UTC, idle cap and source ids.
 */
export class StudyTracker {
  private settings?: StudySettings;
  private current?: Session;
  private focus?: Session;
  private pomodoro?: PomodoroState;
  private paused = false;
  private failed = false;
  private queue = Promise.resolve();
  private checkpoint?: number;
  private deadline?: number;
  private lastActivity = 0;

  constructor(
    private send: (pulse: StudyPulse) => Promise<boolean>,
    private foreground: () => boolean,
    private notify: (status: StudyStatusValue) => void,
  ) {}

  configure(next: StudySettings) {
    if (this.settings?.generation !== next.generation || !next.enabled) this.dispose();
    this.settings = next;
    this.failed = false;
    this.schedule();
  }

  private create(area: StudyArea): Session {
    return {
      ...area, generation: this.settings!.generation, id: crypto.randomUUID(),
      running: false, confirmed: false, active: false,
    };
  }

  /** Serialize transitions even if a start is still waiting on IPC at blur. */
  private emit(session: Session, action: "start" | "beat" | "end" | "pause" | "complete") {
    const running = action === "start" || action === "beat";
    const pulse: StudyPulse = {
      action, sessionId: session.id, generation: session.generation,
      kind: session.kind, entityId: session.entityId ?? null,
      courseId: session.courseId ?? null, materialId: session.materialId ?? null,
      active: running && session.active,
    };
    session.running = running;
    if (!running) session.confirmed = false;
    session.active = false;
    this.queue = this.queue.then(async () => {
      try {
        const ok = await this.send(pulse);
        if (!running || (session !== this.current && session !== this.focus)) return;
        if (ok) {
          this.failed = false;
          session.confirmed = true;
          this.display();
        } else {
          // A different foreground owner or a stale lease requires fresh input.
          this.drop(session);
        }
      } catch {
        if (this.settings?.generation !== session.generation || !this.settings?.enabled) return;
        this.failed = true;
        this.drop(session);
      }
    });
  }

  private drop(session: Session) {
    if (session === this.current) this.current = undefined;
    if (session === this.focus) this.focus = undefined;
    this.schedule();
  }

  private display() {
    if (this.failed) this.notify("error");
    else if (this.paused) this.notify("paused");
    else if (this.current?.running && this.current.confirmed || this.focus?.running && this.focus.confirmed) {
      this.notify("running");
    } else if (this.current && !this.current.running) this.notify("paused");
    else this.notify("hidden");
  }

  private running() {
    return this.current?.running || this.focus?.running;
  }

  private schedule() {
    window.clearTimeout(this.deadline);
    if (this.running()) {
      this.checkpoint ??= window.setInterval(this.beat, CHECKPOINT);
      this.deadline = window.setTimeout(() => this.blur(),
        this.lastActivity + this.settings!.idleSeconds * 1000 - Date.now());
    } else {
      window.clearInterval(this.checkpoint);
      this.checkpoint = undefined;
    }
    this.display();
  }

  private beat = () => {
    const age = Date.now() - this.lastActivity;
    if (!this.foreground() || age < 0 || age >= this.settings!.idleSeconds * 1000) {
      this.blur();
      return;
    }
    if (this.current?.running) this.emit(this.current, "beat");
    if (this.focus?.running) this.emit(this.focus, "beat");
  };

  private touch(session: Session) {
    this.lastActivity = Date.now();
    session.active = true;
    if (!session.running) this.emit(session, "start");
  }

  activity(area: StudyArea) {
    if (!this.settings?.enabled || this.paused || !this.foreground()) return;
    if (this.current && this.current.key !== area.key) this.emit(this.current, "end");
    if (this.current?.key !== area.key) this.current = this.create(area);
    this.touch(this.current);
    this.touchFocus();
    this.schedule();
  }

  detach(key: string) {
    if (this.current?.key !== key) return;
    this.emit(this.current, "end");
    this.current = undefined;
    this.blur();
  }

  private touchFocus() {
    const timer = this.pomodoro;
    if (!timer?.focusId || timer.phase !== "focus" || timer.status !== "running"
        || !timer.targetEndAtMs || timer.targetEndAtMs <= Date.now()) return;
    this.focus ??= this.create({ key: timer.focusId, entityId: timer.focusId, kind: "focus" });
    this.touch(this.focus);
  }

  /** Storage sync and rehydration may stop a timer, never attest to user activity. */
  timer(timer: PomodoroState, explicit: boolean) {
    this.pomodoro = timer;
    if (this.focus) {
      if (timer.focusId !== this.focus.key || timer.phase !== "focus" || timer.status === "idle") {
        this.emit(this.focus, "end");
        this.focus = undefined;
      } else if (timer.status === "completed") {
        const confirmed = this.focus.running && this.foreground() && !this.paused;
        this.emit(this.focus, confirmed ? "complete" : "end");
        this.focus = undefined;
      } else if (timer.status === "paused" && this.focus.running) {
        this.emit(this.focus, "pause");
      }
    }
    if (explicit && this.settings?.enabled && !this.paused && this.foreground()) this.touchFocus();
    this.schedule();
  }

  blur() {
    if (this.current?.running) this.emit(this.current, "pause");
    if (this.focus?.running) this.emit(this.focus, "pause");
    this.schedule();
  }

  togglePause() {
    if (this.running()) {
      this.paused = true;
      this.blur();
    } else if (this.foreground() && this.settings?.enabled) {
      this.paused = false;
      this.failed = false;
      if (this.current) this.touch(this.current);
      this.touchFocus();
      this.schedule();
    }
  }

  dispose() {
    if (this.current) this.emit(this.current, "end");
    if (this.focus) this.emit(this.focus, "end");
    this.current = this.focus = undefined;
    this.paused = this.failed = false;
    this.settings = undefined;
    this.schedule();
  }
}
