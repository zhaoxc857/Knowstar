import { useLayoutEffect, useRef, useState, type PointerEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import { cropPage } from "./noteSources";

type Point = { x: number; y: number };

function bounds(a: Point, b: Point) {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) };
}

export function PageCapture({ region, page, finish }: {
  region: RefObject<HTMLElement | null>;
  page: number;
  finish: (result?: QuickNoteRef, error?: boolean) => void;
}) {
  const { t } = useTranslation();
  const [area, setArea] = useState<ReturnType<typeof bounds>>();
  const from = useRef<Point | null>(null);
  const [target, setTarget] = useState<HTMLCanvasElement | HTMLImageElement>();
  useLayoutEffect(() => {
    const surface = region.current?.querySelector<HTMLCanvasElement | HTMLImageElement>(`[data-note-surface="${page}"]`);
    if (!surface || !surface.parentElement) {
      finish(undefined, true);
      return;
    }
    setTarget(surface);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) {
        e.preventDefault();
        e.stopPropagation();
        finish();
      }
    };
    document.addEventListener("keydown", onKey, true);
    return () => document.removeEventListener("keydown", onKey, true);
  }, [page, region, finish]);
  if (!target?.parentElement) return null;

  function point(e: PointerEvent<HTMLDivElement>) {
    const box = e.currentTarget.getBoundingClientRect();
    const clamp = (v: number) => Math.min(1, Math.max(0, v));
    return { x: clamp((e.clientX - box.left) / box.width), y: clamp((e.clientY - box.top) / box.height) };
  }

  return <>
    {createPortal(
      <div className="absolute inset-0 z-[12] cursor-crosshair touch-none select-none ring-2 ring-inset ring-primary"
        data-quick-note-capture data-testid="note-crop" onPointerDown={e => {
          if (!e.isPrimary || e.button !== 0) return;
          e.preventDefault();
          e.currentTarget.setPointerCapture(e.pointerId);
          from.current = point(e);
        }}
        onPointerMove={e => { if (from.current && e.isPrimary) setArea(bounds(from.current, point(e))); }}
        onPointerCancel={() => finish()}
        onPointerUp={e => {
          if (!from.current || !e.isPrimary) return;
          const rect = bounds(from.current, point(e));
          from.current = null;
          const id = crypto.randomUUID();
          try {
            if (target.dataset.noteSurface !== String(page)) throw new Error();
            const pngBase64 = cropPage(target, rect);
            finish({ id, kind: "image", pageStart: page, pageEnd: page, rect, attachmentId: id, pngBase64 });
          } catch { finish(undefined, true); }
        }}>
        {area && <div className="pointer-events-none absolute border-2 border-primary bg-primary/10"
          style={{ left: area.x * 100 + "%", top: area.y * 100 + "%", width: area.width * 100 + "%", height: area.height * 100 + "%" }} />}
      </div>, target.parentElement)}
    <button type="button" className="absolute left-1/2 top-full z-30 mt-2 inline-flex max-w-[96%] -translate-x-1/2 items-center gap-2 rounded-full border bg-background px-3 py-2 text-xs text-primary-text shadow-md hover:bg-muted"
      onClick={() => finish()}>{t("quickNotes.cropHint")} <X className="size-3.5" /></button>
  </>;
}
