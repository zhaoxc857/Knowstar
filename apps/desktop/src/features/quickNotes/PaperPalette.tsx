import { useEffectEvent, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { RotateCcw } from "lucide-react";
import { hexToHsv, hsvToHex, isHex, type Hex, type Hsv } from "@/lib/color";

interface Props {
  anchor: HTMLButtonElement;
  initial: Hex;
  opacity: number;
  onOpacityChange: (value: number) => void;
  onChange: (color: Hex) => void;
  onRestore: () => void;
  onClose: () => void;
}

const clamp = (value: number) => Math.min(1, Math.max(0, value));

function parseHex(text: string, shorthand = false) {
  let digits = text.trim().replace(/^#/, "").toLowerCase();
  if (shorthand && digits.length === 3) digits = digits.replace(/./g, "$&$&");
  const hex = "#" + digits;
  return isHex(hex) ? hex : null;
}

// Mount outside the paper so the picker is never cropped by a narrow dock or
// tinted by the paper's own foreground and background variables.
export function PaperPalette({ anchor, initial, opacity, onOpacityChange, onChange, onRestore, onClose }: Props) {
  const { t } = useTranslation();
  const panel = useRef<HTMLDivElement>(null);
  const [hsv, setHsv] = useState(() => hexToHsv(initial));
  const [text, setText] = useState(initial.toUpperCase());
  const hex = hsvToHex(hsv);
  const close = useEffectEvent(onClose);

  useLayoutEffect(() => {
    const popup = panel.current!;
    const note = anchor.closest<HTMLElement>(".ks-note-paper");
    function position() {
      const button = anchor.getBoundingClientRect();
      const bounds = note?.getBoundingClientRect();
      const { offsetWidth: w, offsetHeight: h } = popup;
      let left = button.right - w;
      let top = button.bottom + 6;
      if (bounds && (bounds.left >= w + 16 || bounds.right + w + 16 <= innerWidth)) {
        left = bounds.left >= w + 16 ? bounds.left - w - 8 : bounds.right + 8;
        top = bounds.top;
      } else if (top + h + 8 > innerHeight && button.top > h + 12) {
        top = button.top - h - 6;
      }
      popup.style.left = Math.max(8, Math.min(left, innerWidth - w - 8)) + "px";
      popup.style.top = Math.max(8, Math.min(top, innerHeight - h - 8)) + "px";
    }
    function outside(event: Event) {
      if (event.target instanceof Node && !popup.contains(event.target) && !anchor.contains(event.target)) close();
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      close();
      anchor.focus({ preventScroll: true });
    }
    position();
    popup.focus({ preventScroll: true });
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside, true);
    window.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside, true);
      window.removeEventListener("keydown", escape, true);
    };
  }, [anchor]);

  function pick(next: Hsv) {
    const value = hsvToHex(next);
    setHsv(next);
    setText(value.toUpperCase());
    onChange(value);
  }

  function point(event: PointerEvent<HTMLDivElement>) {
    const rect = event.currentTarget.getBoundingClientRect();
    pick({ h: hsv.h, s: clamp((event.clientX - rect.left) / rect.width),
      v: clamp(1 - (event.clientY - rect.top) / rect.height) });
  }

  function edit(value: string, finish = false) {
    const parsed = parseHex(value, finish);
    setText(finish ? (parsed ?? hex).toUpperCase() : value);
    if (parsed && parsed !== hex) {
      setHsv(hexToHsv(parsed, hsv.h));
      onChange(parsed);
    }
  }

  const label = t("quickNoteWindow.color");
  return createPortal(
    <div ref={panel} role="dialog" aria-label={label} tabIndex={-1}
      className="fixed z-[70] max-h-[calc(100vh-16px)] w-[min(264px,calc(100vw-16px))] space-y-3 overflow-auto rounded-2xl border border-foreground/12 bg-background p-3.5 text-xs text-foreground shadow-xl outline-none">
      <div className="flex items-center justify-between">
        <span className="font-semibold">{label}</span>
        <button type="button" className="flex items-center gap-1 rounded-md px-1 py-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
          onClick={() => {
            setHsv(hexToHsv(initial));
            setText(initial.toUpperCase());
            onRestore();
          }}>
          <RotateCcw className="size-3" />{t("quickNoteWindow.restoreColor")}
        </button>
      </div>
      <div role="slider" tabIndex={0} data-testid="quick-note-paper-sv" aria-label={t("quickNoteWindow.shade")}
        aria-valuenow={Math.round(hsv.s * 100)}
        aria-valuetext={t("quickNoteWindow.shadeValue", { s: Math.round(hsv.s * 100), v: Math.round(hsv.v * 100) })}
        className="ks-paper-sv relative h-36 cursor-crosshair touch-none select-none rounded-lg"
        style={{ backgroundColor: `hsl(${hsv.h} 100% 50%)` }}
        onPointerDown={e => {
          if (e.button !== 0 || !e.isPrimary) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          point(e);
        }}
        onPointerMove={e => { if (e.currentTarget.hasPointerCapture(e.pointerId)) point(e); }}
        onKeyDown={e => {
          const step = e.shiftKey ? 0.1 : 0.01;
          const dx = e.key === "ArrowRight" ? step : e.key === "ArrowLeft" ? -step : 0;
          const dy = e.key === "ArrowUp" ? step : e.key === "ArrowDown" ? -step : 0;
          if (!dx && !dy) return;
          e.preventDefault();
          pick({ ...hsv, s: clamp(hsv.s + dx), v: clamp(hsv.v + dy) });
        }}>
        <span className="ks-paper-thumb pointer-events-none absolute -translate-x-1/2 -translate-y-1/2"
          style={{ left: hsv.s * 100 + "%", top: (1 - hsv.v) * 100 + "%", background: hex }} />
      </div>
      <input type="range" min={0} max={360} value={Math.round(hsv.h)} className="ks-paper-hue block w-full cursor-pointer"
        data-testid="quick-note-paper-hue" aria-label={t("quickNoteWindow.hue")}
        onChange={e => pick({ ...hsv, h: e.target.valueAsNumber })} />
      <label className="block space-y-2">
        <span className="flex items-center justify-between font-medium">
          {t("quickNoteWindow.opacity")}
          <span className="tabular-nums text-muted-foreground">{opacity}%</span>
        </span>
        <input type="range" min={0} max={100} step={1} value={opacity} data-testid="quick-note-paper-opacity"
          aria-label={t("quickNoteWindow.opacity")} aria-valuetext={`${opacity}%`}
          className="ks-paper-opacity block w-full cursor-pointer"
          style={{ backgroundImage: `linear-gradient(to right, transparent, ${hex}), var(--checks)` }}
          onChange={e => onOpacityChange(e.target.valueAsNumber)} />
      </label>
      <div className="flex items-center gap-2">
        <span aria-hidden className="size-8 shrink-0 rounded-lg border border-foreground/15" style={{ background: hex }} />
        <input type="text" spellCheck={false} aria-label={t("quickNoteWindow.hex")} placeholder="#RRGGBB"
          data-testid="quick-note-paper-hex" value={text} aria-invalid={!parseHex(text, true)}
          className="h-8 min-w-0 flex-1 rounded-lg border border-foreground/15 bg-muted/40 px-2.5 font-mono uppercase tracking-wide aria-invalid:border-destructive"
          onFocus={e => e.target.select()} onChange={e => edit(e.target.value)}
          onBlur={() => edit(text, true)}
          onKeyDown={e => { if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur(); }} />
        <button type="button" className="h-8 rounded-lg bg-primary px-3 font-medium text-primary-foreground hover:bg-primary/90"
          data-testid="quick-note-paper-done" onClick={() => { onClose(); anchor.focus({ preventScroll: true }); }}>
          {t("quickNoteWindow.done")}
        </button>
      </div>
    </div>, document.body,
  );
}
