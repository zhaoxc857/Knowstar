import { useRef, useState, type PointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { PomodoroMini } from "./PomodoroMini";
import { hidePomodoroWindow, usePomodoroOverlayVisible } from "./pomodoroWindow";

export function PomodoroOverlay() {
  const visible = usePomodoroOverlayVisible();
  const { t } = useTranslation();
  const [position, setPosition] = useState<{ x: number; y: number }>();
  const drag = useRef<{ x: number; y: number; id: number } | null>(null);

  if (!visible) return null;

  function beginDrag(event: PointerEvent<HTMLElement>) {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    if (event.target.closest("button, a, input, select, textarea, [role=button]")) return;
    const rect = event.currentTarget.getBoundingClientRect();
    drag.current = { x: event.clientX - rect.left, y: event.clientY - rect.top, id: event.pointerId };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  return (
    <aside
      aria-label={t("home.bento.pomodoroTitle")}
      data-testid="pomodoro-overlay"
      className="fixed z-[70] h-[110px] w-[min(300px,calc(100vw-16px))] touch-none rounded-2xl shadow-xl"
      style={{
        left: position ? `clamp(8px, ${position.x}px, 100vw - 308px)` : undefined,
        right: position ? undefined : "min(20px, 2vw)",
        top: `clamp(8px, ${position?.y ?? 72}px, 100vh - 118px)`,
      }}
      onPointerDown={beginDrag}
      onPointerMove={(event) => {
        const start = drag.current;
        if (start?.id === event.pointerId) {
          setPosition({ x: event.clientX - start.x, y: event.clientY - start.y });
        }
      }}
      onLostPointerCapture={() => { drag.current = null; }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          void hidePomodoroWindow();
        }
      }}
    >
      <PomodoroMini />
    </aside>
  );
}
