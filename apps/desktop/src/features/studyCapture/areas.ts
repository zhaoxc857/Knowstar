import { useId, useLayoutEffect } from "react";
import type { StudyArea, StudyTracker } from "./tracker";

const mounted = new Map<string, StudyArea>();
let tracker: StudyTracker | undefined;

/** A null context is a boundary too. A busy nested editor must never fall
 * through to the surrounding reader. No DOM-supplied source IDs are trusted. */
export function useStudyArea(context: Omit<StudyArea, "key"> | null) {
  const key = useId();
  const { kind, courseId, materialId, entityId } = context ?? {};
  useLayoutEffect(() => {
    if (!kind) return;
    mounted.set(key, { key, kind, courseId, materialId, entityId });
    return () => {
      mounted.delete(key);
      tracker?.detach(key);
    };
  }, [key, kind, courseId, materialId, entityId]);
  return key;
}

/** Called by existing shortcut handlers only after they handle a key. */
export function studyShortcut(event: Pick<Event, "isTrusted">, key: string) {
  const area = mounted.get(key);
  if (event.isTrusted && area) tracker?.activity(area);
}

export function readerShortcut(event: KeyboardEvent, materialId: string) {
  for (const area of mounted.values()) {
    if (area.kind === "read" && area.materialId === materialId) {
      studyShortcut(event, area.key);
      return;
    }
  }
}

export function observeStudyAreas(recorder: StudyTracker) {
  tracker = recorder;
  // Only classify the nearest opt-in container. A scroll event can also come
  // from autoscrolling streamed output, so count the gesture, never scrolling.
  const signal = (event: Event) => {
    if (!event.isTrusted || !(event.target instanceof Element)) return;
    const target = event.target.closest<HTMLElement>("[data-study-area],[data-study-control]");
    if (target?.hasAttribute("data-study-control")) return;
    const area = mounted.get(target?.dataset.studyArea ?? "");
    if (area) recorder.activity(area);
    else if (event.type !== "keydown" || event.target !== document.body) recorder.blur();
  };
  const types = ["pointerdown", "wheel", "input", "keydown"];
  for (const type of types) document.addEventListener(type, signal, { capture: true, passive: true });
  return () => {
    for (const type of types) document.removeEventListener(type, signal, true);
    if (tracker === recorder) tracker = undefined;
  };
}
