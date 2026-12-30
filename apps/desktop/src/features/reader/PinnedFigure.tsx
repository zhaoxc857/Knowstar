import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  Check, ChevronDown, ChevronUp, EyeOff, GripVertical, Layers, LocateFixed,
  Minus, Pin, Plus, SquareDashed, Trash2, Undo2, X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import type { QuickNoteRect, QuickNoteRef } from "@/lib/quickNotesIpc";
import { cn } from "@/lib/utils";
import { MaskedFigure, maskStyle } from "./MaskedFigure";
import { useFigureGestures } from "./useFigureGestures";

interface Props {
  capture: QuickNoteRef;
  onJump: () => void;
  onClose: () => void;
  onSave?: (masks: QuickNoteRect[], answers?: string[]) => Promise<void>;
}

interface Area {
  rect: QuickNoteRect;
  answer: string;
  open: boolean;
}

const MAX_AREAS = 20;

function Tool({ label, children, onClick, disabled }: {
  label: string; children: ReactNode; onClick: () => void; disabled?: boolean;
}) {
  return (
    <Button type="button" size="icon" variant="ghost" className="size-7 shrink-0 text-foreground/80"
      title={label} aria-label={label} onClick={onClick} disabled={disabled}>{children}</Button>
  );
}

/** Keep the session across reader page changes, but never carry masks to a replacement crop. */
export function PinnedFigure(props: Props) {
  return createPortal(<FigurePanel key={props.capture.id} {...props} />, document.body);
}

function FigurePanel({ capture, onJump, onClose, onSave }: Props) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const errorText = useErrorText();
  const [collapsed, setCollapsed] = useState(false);
  const [zoom, setZoom] = useState(100);
  const [drawing, setDrawing] = useState(false);
  const [areas, setAreas] = useState<Area[]>([]);
  const [status, setStatus] = useState<"idle" | "saving" | "saved">("idle");
  const [error, setError] = useState("");
  const [tooSmall, setTooSmall] = useState(false);
  const [missing, setMissing] = useState(!capture.pngBase64);
  const canvas = useRef<HTMLDivElement>(null);
  const handle = useRef<HTMLDivElement>(null);
  const saving = status === "saving";
  const full = areas.length >= MAX_AREAS;
  const open = new Set(areas.flatMap((a, i) => a.open ? [i] : []));
  const title = zh ? "固定截图" : "Pinned image";
  const page = capture.pageStart ? t("quickNotes.page", { page: capture.pageStart }) : title;
  const moveHint = zh ? "拖动或用方向键移动，回车复位" : "Drag or use arrow keys to move. Enter resets position.";
  const drawHint = zh ? "方向键移动，Shift + 方向键缩放，回车确认" : "Arrows move. Shift + arrows resize. Enter adds a mask.";
  const saveLabel = status === "idle" ? (zh ? "生成闪卡" : "Create cards") : t(`quickNotes.${status}`);

  function edit(next: Area[]) {
    setAreas(next);
    setStatus("idle");
    setError("");
    setTooSmall(false);
  }

  const { panel, position, preview, draft, move, draw, cancel } = useFigureGestures(rect => {
    if (!drawing || full || saving) return;
    if (rect.width < 0.01 || rect.height < 0.01) return setTooSmall(true);
    edit([...areas, { rect, answer: "", open: false }]);
    if (areas.length + 1 >= MAX_AREAS) setDrawing(false);
  });

  useLayoutEffect(() => {
    if (drawing) canvas.current?.focus({ preventScroll: true });
  }, [drawing]);

  function stopDrawing() {
    cancel();
    setDrawing(false);
    setTooSmall(false);
  }

  function collapse() {
    stopDrawing();
    setCollapsed(true);
    handle.current?.focus({ preventScroll: true });
  }

  function undo() {
    if (!areas.length || saving) return;
    cancel();
    edit(areas.slice(0, -1));
  }

  async function save() {
    if (!onSave || !areas.length || status !== "idle") return;
    stopDrawing();
    setStatus("saving");
    setError("");
    const masks = areas.map(a => a.rect);
    const answers = areas.map(a => a.answer.trim());
    try {
      if (answers.some(Boolean)) await onSave(masks, answers);
      else await onSave(masks);
      setStatus("saved");
    } catch (reason) {
      setError(errorText(reason) || (zh ? "保存失败，请重试" : "Save failed. Try again."));
      setStatus("idle");
    }
  }

  return (
    <section ref={panel} data-pinned-figure data-testid="pinned-figure" aria-label={title}
      className={cn(
        "ks-glass-dense fixed z-[27] flex max-h-[calc(100dvh-24px)] max-w-[calc(100vw-24px)] flex-col overflow-auto overscroll-contain rounded-2xl border text-xs text-foreground",
        collapsed ? "w-[210px]" : "w-[360px]",
      )}
      style={position}
      onKeyDown={e => {
        e.stopPropagation();
        if (e.defaultPrevented || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
        if (e.key === "Escape") {
          e.preventDefault();
          if (draft) cancel();
          else if (drawing) stopDrawing();
          else if (!collapsed) collapse();
          else onClose();
        } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "z" && !(e.target instanceof HTMLInputElement)) {
          e.preventDefault();
          undo();
        }
      }}>
      <header className="flex shrink-0 select-none items-center gap-0.5 px-2 py-1">
        <div ref={handle} data-testid="pin-move" role="group" tabIndex={0} aria-label={moveHint} title={moveHint}
          className="flex h-7 min-w-0 flex-1 cursor-grab touch-none items-center gap-1.5 rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring active:cursor-grabbing"
          {...move}>
          <GripVertical className="size-3.5 shrink-0 text-muted-foreground" />
          <Pin className="size-3.5 shrink-0 text-primary-text" />
          <span className="truncate font-medium">{page}</span>
        </div>
        {!!capture.pageStart && <Tool label={zh ? "回到原页" : "Go to source page"} onClick={onJump}><LocateFixed /></Tool>}
        {collapsed
          ? <Tool label={zh ? "展开截图" : "Expand image"} onClick={() => setCollapsed(false)}><ChevronDown /></Tool>
          : <Tool label={zh ? "收起截图" : "Collapse image"} onClick={collapse}><ChevronUp /></Tool>}
        <Tool label={zh ? "关闭截图" : "Close pinned image"} onClick={onClose}><X /></Tool>
      </header>
      {!collapsed && (missing
        ? <p role="alert" className="p-3 text-muted-foreground">{t("quickNotes.imageMissing")}</p>
        : <>
          <div className="mx-2 max-h-[min(46dvh,460px)] min-h-10 overflow-auto overscroll-contain rounded-lg border border-foreground/10 bg-muted/50">
            <div ref={canvas} data-testid="pin-surface" style={{ width: zoom + "%" }}
              className={cn("relative mx-auto select-none", drawing && "cursor-crosshair touch-none focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary")}
              {...(drawing && { role: "group", tabIndex: 0, "aria-label": drawHint, title: drawHint, ...draw })}>
              <MaskedFigure pngBase64={capture.pngBase64!} alt={`${title} · ${page}`}
                masks={areas.map(a => a.rect)} revealed={open} onError={() => setMissing(true)}
                onToggle={index => setAreas(areas.map((area, i) => i === index ? { ...area, open: !area.open } : area))} />
              {draft && <div ref={preview} className="pointer-events-none absolute border-2 border-primary bg-primary/20" style={maskStyle(draft)} />}
            </div>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-0.5 px-2 py-1.5">
            <Button type="button" variant={drawing ? "secondary" : "ghost"} size="sm" aria-pressed={drawing}
              disabled={full || saving} className="h-7 gap-1 px-1.5 text-xs" onClick={() => drawing ? stopDrawing() : setDrawing(true)}>
              <SquareDashed />{zh ? "添加遮挡" : "Add mask"}
            </Button>
            {!!areas.length && <>
              <Tool label={zh ? "撤销遮挡" : "Undo mask"} onClick={undo} disabled={saving}><Undo2 /></Tool>
              <Tool label={zh ? "清空遮挡" : "Clear masks"} onClick={() => { cancel(); edit([]); }} disabled={saving}><Trash2 /></Tool>
              <Tool label={zh ? "全部重新遮挡" : "Hide all areas"} disabled={!open.size}
                onClick={() => setAreas(areas.map(area => ({ ...area, open: false })))}><EyeOff /></Tool>
            </>}
            <div className="ml-auto flex items-center">
              <Tool label={t("reader.zoomOut")} onClick={() => setZoom(zoom - 25)} disabled={zoom <= 50}><Minus /></Tool>
              <Button type="button" size="sm" variant="ghost" className="h-7 w-11 px-0 text-xs tabular-nums"
                aria-label={t("reader.zoomReset")} title={t("reader.zoomReset")} onClick={() => setZoom(100)}>{zoom}%</Button>
              <Tool label={t("reader.zoomIn")} onClick={() => setZoom(zoom + 25)} disabled={zoom >= 300}><Plus /></Tool>
            </div>
          </div>
          {(drawing || !!areas.length) && <div className="shrink-0 border-t border-foreground/10 px-3 py-2">
            <div className="flex items-center justify-between gap-2">
              <span role="status" className="text-muted-foreground">
                {tooSmall ? (zh ? "请扩大框选范围" : "Drag a larger area.")
                  : full ? (zh ? `已达 ${MAX_AREAS} 处上限` : `Limit of ${MAX_AREAS} masks reached.`)
                  : drawing ? (zh ? "拖动框选，点击遮挡揭晓" : "Drag to mask. Click to reveal.")
                  : (zh ? `已揭开 ${open.size} / ${areas.length} 处` : `${open.size} of ${areas.length} revealed`)}
              </span>
              {onSave && !!areas.length && (
                <Button type="button" size="sm" aria-live="polite" disabled={status !== "idle"} onClick={save}
                  className="h-7 shrink-0 gap-1 px-2 text-xs">
                  {status === "saved" ? <Check /> : <Layers />}{saveLabel}
                </Button>
              )}
            </div>
            {error && <p role="alert" className="mt-1 max-h-16 overflow-auto break-words text-destructive">{error}</p>}
            {onSave && !!areas.length && <details className="mt-1 text-muted-foreground">
              <summary className="cursor-pointer py-0.5 hover:text-foreground">
                {zh ? "填写图中原文（可选）" : "Add answers from the image (optional)"}
              </summary>
              <div className="mt-1 max-h-[min(25dvh,160px)] space-y-1 overflow-auto overscroll-contain pr-1">
                <p>{zh ? "请核对原图，确认图中其他位置没有露出答案。留空则只做自评。" : "Check that answers are hidden everywhere in the image. Leave blank for self-assessment."}</p>
                {areas.map((area, i) => <label key={i} className="flex items-center gap-2 text-foreground">
                  <span className="w-4 text-center tabular-nums">{i + 1}</span>
                  <input type="text" className="min-w-0 flex-1 rounded-md border border-input bg-background px-2 py-1 focus-visible:outline-2 focus-visible:outline-ring"
                    aria-label={zh ? `第 ${i + 1} 处原文` : `Answer for area ${i + 1}`}
                    disabled={saving} maxLength={200} value={area.answer} autoComplete="off"
                    onChange={event => edit(areas.map((a, j) => j === i ? { ...a, answer: event.target.value } : a))} />
                </label>)}
              </div>
            </details>}
          </div>}
        </>)}
    </section>
  );
}
