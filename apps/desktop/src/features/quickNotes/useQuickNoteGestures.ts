import { useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { constrain, dockLayout, MIN_DOCK_HEIGHT, resizeRect, type NoteRect, type useNoteWorkspace } from "./quickNoteLayout";
import { useQuickNoteWindow } from "./quickNoteWindow";

type Gesture = "move" | "resize" | "split";
type Drag = { id: number; x: number; y: number; rect: NoteRect };
type Preview = { rect: NoteRect; ratio?: never } | { rect?: never; ratio: number };

export function useQuickNoteGestures(workspace: ReturnType<typeof useNoteWorkspace>) {
  const { area, tutor, maxDock, initial } = workspace;
  const { mode, lastMode, rect: saved, ratio, setRect, setRatio } = useQuickNoteWindow();
  const start = useRef<Drag | null>(null);
  const [preview, setPreview] = useState<Preview | null>(null);
  const dock = dockLayout(workspace, preview?.ratio ?? ratio);
  const rect = lastMode === "docked" ? dock.rect : constrain(preview?.rect ?? saved ?? initial, area);

  function cancel() {
    start.current = null;
    setPreview(null);
  }
  useLayoutEffect(() => {
    cancel();
    window.addEventListener("blur", cancel);
    return () => window.removeEventListener("blur", cancel);
  }, [mode]);

  function adjust(gesture: Gesture, from: NoteRect, dx: number, dy: number): Preview {
    if (gesture === "split" && tutor) {
      return { ratio: Math.min(maxDock, Math.max(MIN_DOCK_HEIGHT, from.height - dy)) / tutor.side.height };
    }
    if (gesture === "resize") return { rect: resizeRect(from, dx, dy, area) };
    return { rect: constrain({ ...from, left: from.left + dx, top: from.top + dy }, area, true) };
  }

  function commit(next: Preview) {
    if (next.rect) setRect(next.rect);
    else setRatio(next.ratio);
  }

  function handlers(gesture: Gesture) {
    return {
      onDoubleClick: gesture === "move" ? () => setRect(null) : undefined,
      onPointerDown(event: PointerEvent<HTMLElement>) {
        if (event.button !== 0 || start.current) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        start.current = { id: event.pointerId, x: event.clientX, y: event.clientY, rect };
      },
      onPointerMove(event: PointerEvent<HTMLElement>) {
        const drag = start.current;
        if (drag?.id !== event.pointerId) return;
        setPreview(adjust(gesture, drag.rect, event.clientX - drag.x, event.clientY - drag.y));
      },
      onPointerUp(event: PointerEvent<HTMLElement>) {
        const drag = start.current;
        if (drag?.id !== event.pointerId) return;
        const dx = event.clientX - drag.x;
        const dy = event.clientY - drag.y;
        if (dx || dy) commit(adjust(gesture, drag.rect, dx, dy));
        cancel();
      },
      onLostPointerCapture: cancel,
      onPointerCancel: cancel,
      onKeyDown(event: KeyboardEvent<HTMLElement>) {
        if (gesture === "move" && event.key === "Enter" && !event.nativeEvent.isComposing) {
          event.preventDefault();
          setRect(null);
          return;
        }
        const dx = event.key === "ArrowLeft" ? -24 : event.key === "ArrowRight" ? 24 : 0;
        const dy = event.key === "ArrowUp" ? -24 : event.key === "ArrowDown" ? 24 : 0;
        if (!(dx || dy) || (gesture === "split" && !dy)) return;
        event.preventDefault();
        commit(adjust(gesture, rect, dx, dy));
      },
    };
  }

  return { rect, dock, handlers };
}
