import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import type { BentoWidgetId } from "@/stores/uiStyleStore";
import { adjustPlacement, alignGesture, type Frame, type Gesture, type HomeLayout, type Tile } from "./homeWidgetLayout";

interface Drag {
  pointer: number;
  start: Frame;
  neighbours: Tile[];
  x: number;
  y: number;
  frame?: number;
}

export function useWidgetGestures(
  root: RefObject<HTMLDivElement | null>, width: number, layout: HomeLayout,
  commit: (id: BentoWidgetId, next: HomeLayout) => void,
) {
  const { t } = useTranslation();
  const drag = useRef<Drag | null>(null);
  const [preview, setPreview] = useState<HomeLayout | null>(null);

  function cancel() {
    if (drag.current?.frame != null) cancelAnimationFrame(drag.current.frame);
    drag.current = null;
    setPreview(null);
  }

  useEffect(() => {
    function escape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape" && drag.current) {
        event.preventDefault();
        cancel();
      }
    }
    window.addEventListener("keydown", escape, true);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("blur", cancel);
      cancel();
    };
  }, []);

  function handlers(id: BentoWidgetId, start: Frame, gesture: Gesture, label: string, tiles: Tile[]) {
    const name = t(gesture === "move" ? "home.bento.move" : "home.bento.resize", { name: label });
    function update(event: PointerEvent<HTMLButtonElement>, finish: boolean) {
      const origin = drag.current;
      const desktop = root.current;
      if (!desktop || !origin || origin.pointer !== event.pointerId) return;
      if (origin.frame != null) cancelAnimationFrame(origin.frame);

      // Use content coordinates so dragging past the visible page works with a
      // mouse, trackpad or touchscreen, even if the pointer stops at an edge.
      const main = desktop.closest("main");
      if (!finish && main) {
        const viewport = main.getBoundingClientRect();
        const speed = event.clientY > viewport.bottom - 32 ? 10 : event.clientY < viewport.top + 48 ? -10 : 0;
        if (speed && (speed > 0 ? main.scrollTop + main.clientHeight < main.scrollHeight : main.scrollTop > 0)) {
          origin.frame = requestAnimationFrame(() => {
            main.scrollTop += speed;
            update(event, false);
          });
        }
      }
      const bounds = desktop.getBoundingClientRect();
      const x = Math.round(event.clientX - bounds.left - origin.x);
      const y = Math.round(event.clientY - bounds.top - origin.y);
      const { dx, dy } = event.altKey
        ? { dx: x, dy: y }
        : alignGesture(width, origin.start, origin.neighbours, gesture, x, y);
      const next = dx || dy ? adjustPlacement(layout, width, id, origin.start, gesture, dx, dy) : null;
      if (finish) {
        if (next) commit(id, next);
        cancel();
      } else setPreview(next);
    }
    return {
      "aria-label": name, title: name,
      onPointerDown(event: PointerEvent<HTMLButtonElement>) {
        if (event.button !== 0 || drag.current) return;
        event.preventDefault();
        const bounds = root.current!.getBoundingClientRect();
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = {
          start, pointer: event.pointerId,
          neighbours: tiles.filter(tile => tile.id !== id),
          x: event.clientX - bounds.left, y: event.clientY - bounds.top,
        };
      },
      onPointerMove: (event: PointerEvent<HTMLButtonElement>) => update(event, false),
      onPointerUp: (event: PointerEvent<HTMLButtonElement>) => update(event, true),
      onPointerCancel: cancel,
      onLostPointerCapture: cancel,
      onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
        if (drag.current) return;
        const step = event.shiftKey ? 1 : 16;
        const dx = event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0;
        const dy = event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0;
        if (!dx && !dy) return;
        event.preventDefault();
        commit(id, adjustPlacement(layout, width, id, start, gesture, dx, dy));
      },
    };
  }

  return { preview, handlers };
}
