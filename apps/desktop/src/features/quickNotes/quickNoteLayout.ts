import { useLayoutEffect, useState } from "react";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

export type NoteRect = Pick<DOMRect, "left" | "top" | "width" | "height">;
export const MIN_DOCK_HEIGHT = 200;
const GAP = 12;
const MIN_WIDTH = 300;
const MIN_HEIGHT = 240;

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

export function constrain(rect: NoteRect, area: DOMRect, snap = false): NoteRect {
  const width = clamp(rect.width, MIN_WIDTH, Math.min(640, area.width));
  const height = clamp(rect.height, MIN_HEIGHT, Math.min(area.height, Math.max(MIN_HEIGHT, Math.floor(area.height * 0.75))));
  function place(value: number, min: number, max: number) {
    if (snap && value <= min + GAP) return min;
    if (snap && value >= max - GAP) return max;
    return clamp(value, min, max);
  }
  return {
    left: place(rect.left, area.left, area.right - width),
    top: place(rect.top, area.top, area.bottom - height),
    width, height,
  };
}

export function resizeRect(rect: NoteRect, dx: number, dy: number, area: DOMRect) {
  const width = Math.min(rect.width + dx, area.right - rect.left);
  const height = Math.min(rect.height + dy, area.bottom - rect.top);
  return constrain({ ...rect, width, height }, area);
}

function measureWorkspace() {
  const main = document.querySelector("[data-quick-note-workspace]")?.getBoundingClientRect();
  const reader = main?.width ? main : new DOMRect(0, 0, window.innerWidth, window.innerHeight);
  const rail = document.querySelector<HTMLElement>("[data-quick-note-rail]");
  const side = rail?.getBoundingClientRect();
  const messages = rail?.querySelector("[data-quick-note-tutor-messages]")?.getBoundingClientRect();
  const composer = rail?.querySelector("[data-quick-note-tutor-composer]")?.getBoundingClientRect();
  const right = Math.max(reader.right, side?.right ?? 0);
  const area = new DOMRect(reader.left, reader.top, right - reader.left, reader.height);
  const tutor = side?.width && messages && composer ? { side, messages, composer } : null;

  // An existing conversation gets its own scrollable area above the paper.
  // Measure against the composer, whose top is independent of the spacer.
  const top = Math.max(area.top, messages?.top ?? 0) + GAP;
  const room = (composer?.top ?? 0) - GAP - top;
  const overTutor = !!tutor && tutor.side.width >= MIN_WIDTH + GAP && room >= MIN_HEIGHT;
  const gap = overTutor && room >= MIN_HEIGHT + 72
    ? rail?.querySelector<HTMLElement>("[data-quick-note-tutor-gap]") : null;
  const paperHeight = gap ? clamp(room - 230, MIN_HEIGHT, 400) : Math.min(400, room);
  const edge = overTutor ? tutor.side : reader;
  const width = Math.min(400, Math.max(MIN_WIDTH, edge.width - 2 * GAP));
  const toolbar = document.querySelector("[data-quick-note-toggle]")?.getBoundingClientRect();
  const initial = constrain({
    left: edge.right - GAP - width,
    top: overTutor ? top + (gap ? room - paperHeight : 0) : Math.max(reader.top, toolbar?.bottom ?? 0) + GAP,
    width,
    height: overTutor ? paperHeight : 400,
  }, area);

  // The composer can grow (multiline input, model picker, banners). Preserve it
  // and a scrollable message viewport even with a selection above the chat.
  const maxDock = tutor
    ? Math.floor(tutor.side.height - Math.max(220, tutor.messages.top - tutor.side.top + tutor.composer.height + 72))
    : 0;
  const floatSpace = gap ? { target: gap, height: initial.height + 2 * GAP } : null;
  return { area, rail, tutor, initial, floatSpace, maxDock, side };
}

export function useNoteWorkspace(visible: boolean) {
  const tutorOpen = useTutorDrawerStore(s => s.isOpen);
  const [workspace, setWorkspace] = useState(measureWorkspace);
  useLayoutEffect(() => {
    if (!visible) return;
    const measure = () => setWorkspace(measureWorkspace());
    const observer = new ResizeObserver(measure);
    function observeLayout() {
      observer.disconnect();
      children.disconnect();
      const rail = document.querySelector("[data-quick-note-rail]");
      const chat = rail?.querySelector("[data-quick-note-tutor-messages]")?.parentElement;
      // Watch the chat structure, never the text nodes updated by streaming.
      // Suspense replaces the whole loading rail, sometimes at the same width.
      if (rail?.getAttribute("aria-busy") === "true" && rail.parentElement) {
        children.observe(rail.parentElement, { childList: true });
      }
      if (rail && tutorOpen) children.observe(rail, { childList: true });
      if (chat) children.observe(chat, { childList: true });
      document.querySelectorAll(
        "[data-quick-note-workspace], [data-quick-note-rail], [data-quick-note-toggle], " +
        "[data-quick-note-tutor-messages], [data-quick-note-tutor-composer]",
      ).forEach(el => observer.observe(el));
      measure();
    }
    const children = new MutationObserver(observeLayout);
    observeLayout();
    window.addEventListener("resize", measure);
    return () => {
      children.disconnect();
      observer.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [visible, tutorOpen]);
  return workspace;
}

export function dockLayout({ area, rail, tutor, maxDock, side }: ReturnType<typeof measureWorkspace>, ratio: number) {
  if (tutor) {
    const { left, width, top, height, bottom } = tutor.side;
    const split = maxDock >= MIN_DOCK_HEIGHT;
    const size = split ? clamp(Math.round(height * ratio), MIN_DOCK_HEIGHT, maxDock) : height;
    return {
      rect: { left, width, top: split ? bottom - size : top, height: size },
      reserve: split, split,
    };
  }
  // The same right rail can contain the note alone. On a narrow display it
  // temporarily overlays the reader instead of taking away its last column.
  const width = Math.min(400, area.width);
  const reserve = !!rail && area.width >= width + 480;
  const bounds = reserve && side?.height ? side : area;
  return {
    rect: { left: area.right - width, top: bounds.top, width, height: bounds.height },
    reserve, split: false,
  };
}
