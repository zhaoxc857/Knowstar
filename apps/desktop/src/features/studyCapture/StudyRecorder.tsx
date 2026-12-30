import { isTauri } from "@tauri-apps/api/core";
import { Pause, Play, RefreshCw } from "lucide-react";
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { create } from "zustand";
import { getStudySettings, studyPulse } from "@/lib/profileIpc";
import {
  getUiStyleSnapshot, POMODORO_STARTED_EVENT, POMODORO_STORAGE_KEY, UI_STYLE_CHANGE_EVENT,
} from "@/stores/uiStyleStore";
import { observeStudyAreas } from "./areas";
import { StudyTracker, type StudyStatusValue } from "./tracker";

const SETTINGS_CHANGED = "knowstar-study-settings";
const useStatus = create<{ status: StudyStatusValue; toggle?: () => void }>(() => ({ status: "hidden" }));

export function StudyRecorder() {
  useEffect(() => {
    if (!isTauri()) return;
    const foreground = () => document.visibilityState === "visible" && document.hasFocus();
    let disposed = false;
    let revision = 0;
    const display = (status: StudyStatusValue) => {
      if (!disposed && useStatus.getState().status !== status) useStatus.setState({ status });
    };
    const tracker = new StudyTracker(studyPulse, foreground, display);
    const unbind = observeStudyAreas(tracker);
    const refresh = async () => {
      const request = ++revision;
      try {
        const settings = await getStudySettings();
        if (!disposed && request === revision) tracker.configure(settings);
      } catch {
        if (disposed || request !== revision) return;
        tracker.dispose();
        display("error");
      }
    };
    const syncTimer = () => tracker.timer(getUiStyleSnapshot().pomodoro, false);
    const startTimer = () => tracker.timer(getUiStyleSnapshot().pomodoro, true);
    const storage = (event: StorageEvent) => {
      if (!event.key || event.key === POMODORO_STORAGE_KEY) syncTimer();
    };
    const blur = () => tracker.blur();
    const visibility = () => { if (!foreground()) blur(); };
    const channel = window.BroadcastChannel ? new BroadcastChannel(SETTINGS_CHANGED) : undefined;
    const changed = () => {
      tracker.dispose();
      channel?.postMessage(null);
      void refresh();
    };
    if (channel) channel.onmessage = () => {
      tracker.dispose();
      void refresh();
    };
    useStatus.setState({ toggle: () => {
      if (useStatus.getState().status === "error") void refresh();
      else tracker.togglePause();
    } });
    syncTimer();
    void refresh();
    const events = new AbortController();
    const options = { signal: events.signal };
    window.addEventListener("blur", blur, options);
    window.addEventListener("pagehide", blur, options);
    window.addEventListener("focus", refresh, options);
    document.addEventListener("visibilitychange", visibility, options);
    document.addEventListener("freeze", blur, options);
    window.addEventListener(SETTINGS_CHANGED, changed, options);
    window.addEventListener(UI_STYLE_CHANGE_EVENT, syncTimer, options);
    window.addEventListener(POMODORO_STARTED_EVENT, startTimer, options);
    window.addEventListener("storage", storage, options);
    return () => {
      disposed = true;
      events.abort();
      channel?.close();
      unbind();
      tracker.dispose();
      useStatus.setState({ status: "hidden", toggle: undefined });
    };
  }, []);
  return null;
}

export function StudyStatus() {
  const { t } = useTranslation();
  const { status, toggle } = useStatus();
  if (status === "hidden") return null;
  const label = status === "error" ? t("studyCapture.error") :
    status === "paused" ? t("studyCapture.resume") : t("studyCapture.pause");
  const Icon = status === "error" ? RefreshCw : status === "paused" ? Play : Pause;
  return (
    <button type="button" data-study-control aria-label={label} title={label} onClick={toggle}
      className="inline-flex size-8 shrink-0 items-center justify-center rounded-full border bg-background/60 text-muted-foreground hover:bg-muted focus-visible:outline-ring">
      <Icon aria-hidden className={status === "error" ? "size-3.5 text-destructive" : "size-3.5 text-primary"} />
    </button>
  );
}
