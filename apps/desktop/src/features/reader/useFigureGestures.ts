import { useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { QuickNoteRect } from "@/lib/quickNotesIpc";

const GAP = 12;
const clamp = (n: number, min = 0, max = 1) => Math.max(min, Math.min(n, max));
const round = (n: number) => Math.round(n * 10000) / 10000;
type Point = { x: number; y: number };
type Position = { left: number; top: number };
type Drag = { target: HTMLElement; id: number; start: Point; origin?: Position };

function initialPosition() {
  const reader = document.querySelector("[data-quick-note-workspace]")?.getBoundingClientRect();
  const toolbar = document.querySelector("[data-quick-note-toggle]")?.getBoundingClientRect();
  return { left: (reader?.right || window.innerWidth) - 360 - GAP, top: (toolbar?.bottom || 68) + GAP };
}

function fit(position: Position, box: DOMRect) {
  return {
    left: clamp(position.left, GAP, window.innerWidth - box.width - GAP),
    top: clamp(position.top, GAP, window.innerHeight - box.height - GAP),
  };
}

function bounds(start: Point, end: Point): QuickNoteRect {
  return {
    x: Math.min(start.x, end.x), y: Math.min(start.y, end.y),
    width: round(Math.abs(start.x - end.x)), height: round(Math.abs(start.y - end.y)),
  };
}

function point(event: PointerEvent<HTMLElement>, moving: boolean) {
  const { clientX: x, clientY: y } = event;
  if (moving) return { x, y };
  const box = event.currentTarget.getBoundingClientRect();
  if (!box.width || !box.height) return null;
  return { x: round(clamp((x - box.left) / box.width)), y: round(clamp((y - box.top) / box.height)) };
}

function release(drag: Drag | null) {
  if (drag?.target.hasPointerCapture?.(drag.id)) drag.target.releasePointerCapture(drag.id);
}

export function useFigureGestures(addMask: (rect: QuickNoteRect) => void) {
  const panel = useRef<HTMLElement>(null);
  const gesture = useRef<Drag | null>(null);
  const preview = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(initialPosition);
  const [draft, setDraft] = useState<QuickNoteRect>();

  useLayoutEffect(() => {
    if (draft && !gesture.current) preview.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [draft]);

  function cancel() {
    const drag = gesture.current;
    gesture.current = null;
    release(drag);
    setDraft(undefined);
  }

  useLayoutEffect(() => {
    const element = panel.current!;
    const measure = () => {
      const box = element.getBoundingClientRect();
      setPosition(previous => fit(previous, box));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    window.addEventListener("resize", measure);
    window.addEventListener("blur", cancel);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
      window.removeEventListener("blur", cancel);
      release(gesture.current);
      gesture.current = null;
    };
  }, []);

  function handlers(moving: boolean) {
    function update(event: PointerEvent<HTMLElement>, done: boolean) {
      const drag = gesture.current;
      if (!drag || drag.id !== event.pointerId || drag.target !== event.currentTarget) return;
      const end = point(event, moving);
      if (!end) return cancel();
      if (drag.origin) {
        setPosition(fit({
          left: drag.origin.left + end.x - drag.start.x, top: drag.origin.top + end.y - drag.start.y,
        }, panel.current!.getBoundingClientRect()));
      } else {
        const rect = bounds(drag.start, end);
        if (done) addMask(rect);
        else setDraft(rect);
      }
      if (done) cancel();
    }
    function interrupted(event: PointerEvent<HTMLElement>) {
      if (gesture.current?.id === event.pointerId && gesture.current.target === event.currentTarget) cancel();
    }
    return {
      onPointerDown(event: PointerEvent<HTMLElement>) {
        if (event.button !== 0 || gesture.current || (event.target as Element).closest("button")) return;
        const start = point(event, moving);
        if (!start) return;
        event.preventDefault();
        event.currentTarget.focus({ preventScroll: true });
        event.currentTarget.setPointerCapture?.(event.pointerId);
        gesture.current = { id: event.pointerId, start, origin: moving ? position : undefined, target: event.currentTarget };
        setDraft(undefined);
      },
      onPointerMove: (event: PointerEvent<HTMLElement>) => update(event, false),
      onPointerUp: (event: PointerEvent<HTMLElement>) => update(event, true),
      onPointerCancel: interrupted,
      onLostPointerCapture: interrupted,
      onKeyDown(event: KeyboardEvent<HTMLElement>) {
        if (event.target !== event.currentTarget || gesture.current || event.nativeEvent.isComposing) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          if (moving) setPosition(fit(initialPosition(), panel.current!.getBoundingClientRect()));
          else if (draft) {
            addMask(draft);
            setDraft(undefined);
          }
          return;
        }
        const dx = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
        const dy = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
        if (!dx && !dy) return;
        event.preventDefault();
        if (moving) {
          setPosition(fit({ left: position.left + dx * 24, top: position.top + dy * 24 }, panel.current!.getBoundingClientRect()));
          return;
        }
        const rect = draft ?? { x: 0.4, y: 0.45, width: 0.2, height: 0.1 };
        setDraft(event.shiftKey
          ? { ...rect, width: round(clamp(rect.width + dx / 100, 0.01, 1 - rect.x)), height: round(clamp(rect.height + dy / 100, 0.01, 1 - rect.y)) }
          : { ...rect, x: round(clamp(rect.x + dx / 100, 0, 1 - rect.width)), y: round(clamp(rect.y + dy / 100, 0, 1 - rect.height)) });
      },
    };
  }

  return { panel, position, preview, draft, cancel, move: handlers(true), draw: handlers(false) };
}
