import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getUiStyleSnapshot, resetPomodoro, selectPomodoroPhase, startPausePomodoro } from "@/stores/uiStyleStore";
import type { StudyPulse, StudySettings } from "@/lib/profileIpc";
import { StudyTracker, type StudyArea } from "./tracker";

const settings: StudySettings = {
  generation: 4, startedAt: 1, enabled: true, idleSeconds: 300, timezone: "UTC",
};
const reader: StudyArea = { key: "book", kind: "read", materialId: "m", courseId: "c", entityId: "m" };
const tutor: StudyArea = { key: "chat", kind: "tutor", entityId: "s" };

describe("authenticated foreground study signals", () => {
  let log: StudyPulse[];
  let tracker: StudyTracker;
  let foreground: boolean;
  const actions = () => log.map(p => [p.kind, p.action, p.active]);
  const advance = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

  beforeEach(() => {
    vi.useFakeTimers();
    log = [];
    foreground = true;
    tracker = new StudyTracker(async p => {
      log.push(p);
      return p.action === "start" || p.action === "beat";
    }, () => foreground, () => {});
    tracker.configure(settings);
  });
  afterEach(() => {
    tracker.dispose();
    resetPomodoro();
    vi.useRealTimers();
  });

  it("requires learning activity, checkpoints once per 20 seconds and caps inactivity exactly", async () => {
    await advance(90_000);
    expect(log).toHaveLength(0);
    tracker.activity(reader);
    for (let i = 0; i < 100; i++) tracker.activity(reader);
    await advance(40_000);
    expect(actions()).toEqual([["read", "start", true], ["read", "beat", true], ["read", "beat", false]]);
    await advance(260_000);
    expect(actions().at(-1)).toEqual(["read", "pause", false]);
    const count = log.length;
    await advance(3600_000);
    expect(log).toHaveLength(count);
    tracker.activity(reader);
    await advance();
    expect(log.at(-1)).toMatchObject({ action: "start", sessionId: log[0].sessionId });
  });

  it("closes the old context before switching and does not charge model wait", async () => {
    tracker.activity(reader);
    tracker.activity(tutor);
    await advance();
    tracker.detach("chat");
    await advance(60_000);
    expect(actions()).toEqual([["read", "start", true], ["read", "end", false],
      ["tutor", "start", true], ["tutor", "end", false]]);
    tracker.activity(reader);
    tracker.detach("chat");
    await advance();
    expect(log.at(-1)).toMatchObject({ kind: "read", action: "start", materialId: "m", courseId: "c" });
  });

  it("requires a fresh action after blur, explicit resume after manual pause and forgets old generations", async () => {
    tracker.activity(reader);
    await advance();
    foreground = false;
    tracker.blur();
    tracker.activity(reader);
    foreground = true;
    await advance(30_000);
    expect(actions()).toEqual([["read", "start", true], ["read", "pause", false]]);
    tracker.activity(reader);
    await advance();
    tracker.togglePause();
    tracker.activity(reader);
    await advance();
    expect(log.at(-1)?.action).toBe("pause");
    tracker.togglePause();
    await advance();
    expect(log.at(-1)?.action).toBe("start");
    tracker.configure({ ...settings, enabled: false });
    await advance();
    tracker.activity(reader);
    tracker.configure({ ...settings, generation: 5 });
    await advance(45_000);
    expect(log.at(-1)).toMatchObject({ action: "end", generation: 4 });
    tracker.activity(reader);
    await advance();
    expect(log.at(-1)).toMatchObject({ action: "start", generation: 5 });
    expect(log.at(-1)?.sessionId).not.toBe(log[0].sessionId);
  });

  it("keeps one explicit timer identity across pause/resume, ignores break and unconfirmed restarts", async () => {
    selectPomodoroPhase("focus");
    const first = startPausePomodoro().pomodoro;
    expect(first.focusId).toEqual(expect.any(String));
    tracker.timer(first, false);
    await advance(20_000);
    expect(log).toHaveLength(0);
    tracker.timer(first, true);
    await advance();
    const paused = startPausePomodoro().pomodoro;
    tracker.timer(paused, false);
    await advance(35_000);
    const resumed = startPausePomodoro().pomodoro;
    expect(resumed.focusId).toBe(first.focusId);
    tracker.timer(resumed, true);
    await advance();
    tracker.timer({ ...resumed, status: "completed", targetEndAtMs: null }, false);
    tracker.timer(getUiStyleSnapshot().pomodoro, false);
    selectPomodoroPhase("break");
    tracker.timer(startPausePomodoro().pomodoro, true);
    await advance();
    expect(actions()).toEqual([["focus", "start", true], ["focus", "pause", false],
      ["focus", "start", true], ["focus", "complete", false]]);
    expect(new Set(log.map(p => p.sessionId)).size).toBe(1);
    expect(new Set(log.map(p => p.entityId))).toEqual(new Set([first.focusId]));
  });
});
