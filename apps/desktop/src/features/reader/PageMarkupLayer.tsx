import { memo, useEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  normalizeAnnotationColor, type AnnotationColor, type MaterialAnnotation,
} from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { extendStroke, MARKUP_COLORS, pagePoint, markupFor, type PageMarkup } from "./pageMarkup";
import { usePageMarkup } from "./usePageMarkup";

const PAGE_WIDTH = 1000;

function pathFor(mark: PageMarkup, height: number, thickness: number) {
  const coords = mark.points.map(([x, y]) => [x * PAGE_WIDTH, y * height]);
  const [x, y] = coords[0];
  const [ex, ey] = coords[1] ?? coords[0];
  const start = `M${x} ${y}`;
  if (mark.tool === "rect") return `${start} H${ex} V${ey} H${x} Z`;
  if (mark.tool === "ellipse") {
    const rx = Math.abs(ex - x) / 2;
    const ry = Math.abs(ey - y) / 2;
    const mid = (y + ey) / 2;
    return `M${x} ${mid} a${rx} ${ry} 0 1 0 ${ex - x} 0 a${rx} ${ry} 0 1 0 ${x - ex} 0`;
  }
  if (mark.tool === "arrow") {
    const direction = Math.atan2(ey - y, ex - x);
    const size = Math.min(10 + thickness * 2, Math.hypot(ex - x, ey - y) * 0.45);
    const wing = (angle: number) =>
      `${ex - Math.cos(angle) * size} ${ey - Math.sin(angle) * size}`;
    return `${start} L${ex} ${ey} M${wing(direction + 0.52)} L${ex} ${ey} ${wing(direction - 0.52)}`;
  }
  if (coords.length === 1) return `${start} l0 0`;
  return "M" + coords.map(pair => pair.join(" ")).join(" L");
}

interface MarkProps {
  mark: PageMarkup;
  height: number;
  color: AnnotationColor;
  text?: string;
  interactive?: boolean;
}

const Mark = memo(function Mark({ mark, height, color, text, interactive }: MarkProps) {
  const ink = MARKUP_COLORS[color];
  if (mark.tool === "text") {
    const [x, y] = mark.points[0];
    const fromRight = x > 0.65;
    const fromBottom = y > 0.75;
    return (
      <foreignObject x={0} y={0} width={PAGE_WIDTH} height={height} pointerEvents="none">
        <div
          className="absolute w-max max-w-[42%] overflow-hidden rounded-sm bg-white/90 px-1 font-semibold leading-snug whitespace-pre-wrap [overflow-wrap:anywhere]"
          style={{
            [fromRight ? "right" : "left"]: `${(fromRight ? 1 - x : x) * 100}%`,
            [fromBottom ? "bottom" : "top"]: `${(fromBottom ? 1 - y : y) * 100}%`,
            maxHeight: `${(fromBottom ? y : 1 - y) * 100}%`,
            maxWidth: `${Math.min(42, (fromRight ? x : 1 - x) * 100)}%`,
            pointerEvents: interactive ? "auto" : "none",
            color: `color-mix(in srgb, ${ink} ${color === "amber" ? 56 : 82}%, black)`,
            fontSize: [14, 19, 26][mark.width - 1],
          }}
        >{text}</div>
      </foreignObject>
    );
  }
  const marker = mark.tool === "marker";
  const thickness = (marker ? [10, 18, 28] : [1.6, 3, 5])[mark.width - 1];
  const path = pathFor(mark, height, thickness);
  return (
    <>
      <path
        d={path} fill="none" stroke={marker && color === "amber" ? "#ffda16" : ink}
        strokeWidth={thickness} strokeLinejoin="round" strokeLinecap="round"
        opacity={marker ? 0.43 : 1} pointerEvents="none"
      />
      {interactive && (
        <path d={path} fill="none" stroke="transparent" strokeWidth={Math.max(thickness, 14)} pointerEvents="stroke" />
      )}
    </>
  );
});

function TextDraft({ page, mark, save, cancel }: {
  page: number;
  mark: PageMarkup;
  save: (text: string) => void;
  cancel: () => void;
}) {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const setEditingPage = usePageMarkup()?.setEditingPage;
  useEffect(() => {
    setEditingPage?.(page);
    return () => setEditingPage?.(current => current === page ? null : current);
  }, [page, setEditingPage]);
  const [x, y] = mark.points[0];
  const finish = () => text.trim() ? save(text.trim()) : cancel();
  return (
    <form
      className="pointer-events-auto absolute z-10 w-60 max-w-full rounded-lg border border-primary/50 bg-background p-2 shadow-md"
      style={{
        left: `clamp(0px, ${x * 100}%, 100% - 15rem)`,
        top: `clamp(0px, ${y * 100}%, 100% - 7rem)`,
      }}
      onSubmit={e => { e.preventDefault(); finish(); }}
      onBlur={e => {
        if (!e.currentTarget.contains(e.relatedTarget)) finish();
      }}
    >
      <textarea
        autoFocus rows={2} value={text} maxLength={20000}
        aria-label={t("reader.annotations.noteInputLabel")}
        placeholder={t("reader.markup.textHint")}
        className="block w-full resize-none bg-transparent px-1 py-0.5 text-sm text-foreground outline-none"
        onChange={e => setText(e.target.value)}
        onKeyDown={e => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Escape") {
            e.stopPropagation();
            cancel();
          } else if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            finish();
          }
        }}
      />
      <div className="mt-1 flex justify-end gap-1">
        <Button type="button" variant="ghost" size="sm" onClick={cancel}>{t("reader.markup.cancel")}</Button>
        <Button type="submit" size="sm" disabled={!text.trim()}>{t("reader.annotations.saveAction")}</Button>
      </div>
    </form>
  );
}

interface PageMarkupLayerProps {
  page: number;
  aspectRatio: number;
  annotations: MaterialAnnotation[];
  focusedAnnotationId?: string | null;
}

export function PageMarkupLayer({ page, aspectRatio, annotations, focusedAnnotationId }: PageMarkupLayerProps) {
  const controls = usePageMarkup();
  const { t } = useTranslation();
  const marks = useMemo(() => annotations.flatMap(item => {
    const mark = markupFor(item);
    return mark ? [{ item, mark }] : [];
  }), [annotations]);
  const [draft, setDraft] = useState<PageMarkup | null>(null);
  const pointer = useRef<number | null>(null);
  if (!controls) return null;
  const { open, tool, width, color, add, erase, inspect } = controls;
  const pending = controls.pending.filter(item => item.page === page);
  if (!open && !marks.length && !pending.length) return null;
  const height = PAGE_WIDTH / aspectRatio;
  const drawing = open && tool !== "select" && tool !== "eraser";
  const erasing = open && tool === "eraser";
  const point = (e: PointerEvent<SVGSVGElement>) =>
    pagePoint(e.clientX, e.clientY, e.currentTarget.getBoundingClientRect());

  function begin(e: PointerEvent<SVGSVGElement>) {
    if (!drawing || e.button !== 0 ||
        pointer.current !== null || e.isPrimary === false) return;
    if (draft?.tool === "text") return;
    e.preventDefault();
    window.getSelection()?.removeAllRanges();
    const start = point(e);
    if (tool !== "text") {
      pointer.current = e.pointerId;
      e.currentTarget.setPointerCapture(e.pointerId);
    }
    setDraft({ v: 1, tool, width, points: [start] });
  }

  const cancel = () => {
    pointer.current = null;
    setDraft(null);
  };

  function finish(e: PointerEvent<SVGSVGElement>) {
    if (!draft || pointer.current !== e.pointerId) return;
    const mark = extendStroke(draft, point(e));
    cancel();
    if (mark.points.length === 1 && mark.tool !== "pen" && mark.tool !== "marker") return;
    add({ page, mark, color, text: "" });
  }

  return (
    <div className="pointer-events-none absolute inset-0 z-[5] select-none">
      <svg
        data-testid={`markup-layer-${page}`}
        viewBox={`0 0 ${PAGE_WIDTH} ${height}`}
        className={cn("block size-full overflow-hidden", drawing && "pointer-events-auto cursor-crosshair touch-none")}
        onPointerDown={begin}
        onPointerMove={e => {
          if (pointer.current !== e.pointerId) return;
          const end = point(e);
          setDraft(last => last && extendStroke(last, end));
        }}
        onPointerUp={finish}
        onPointerCancel={cancel}
        onLostPointerCapture={e => { if (pointer.current === e.pointerId) cancel(); }}
      >
        {marks.map(({ item, mark }) => (
          <g
            key={item.id}
            data-mark-id={item.id}
            data-mark-tool={mark.tool}
            className={cn(erasing ? "cursor-cell hover:opacity-50" : "cursor-pointer",
              focusedAnnotationId === item.id && "drop-shadow-[0_0_3px_var(--primary)]")}
            onClick={e => {
              e.stopPropagation();
              if (erasing) erase(item);
              else inspect(item);
            }}
          >
            <title>{item.noteText || t(`reader.markup.${mark.tool}`)}</title>
            <Mark mark={mark} height={height} text={item.noteText}
              color={normalizeAnnotationColor(item.color)} interactive={!drawing} />
          </g>
        ))}
        {pending.map((item, i) => <Mark key={i} {...item} height={height} />)}
        {drawing && draft && draft.tool !== "text" && <Mark mark={draft} height={height} color={color} />}
      </svg>
      {drawing && draft?.tool === "text" && (
        <TextDraft page={page} mark={draft} cancel={cancel} save={text => {
          add({ page, mark: draft, color, text });
          cancel();
        }} />
      )}
    </div>
  );
}
