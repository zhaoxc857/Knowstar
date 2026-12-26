import type { KeyboardEvent, ReactNode } from "react";
import {
  Check, Circle, Eraser, Highlighter, List, Loader2, MousePointer2, MoveUpRight,
  PenLine, Pencil, RectangleHorizontal, Redo2, Slash, Type, Undo2, X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { ANNOTATION_COLORS } from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { MARKUP_COLORS } from "./pageMarkup";
import { usePageMarkup } from "./usePageMarkup";

const tools = [
  ["select", MousePointer2],
  ["pen", Pencil],
  ["marker", Highlighter],
  ["line", Slash],
  ["arrow", MoveUpRight],
  ["rect", RectangleHorizontal],
  ["ellipse", Circle],
  ["text", Type],
  ["eraser", Eraser],
] as const;

const widths = [[1, "thin"], [2, "medium"], [3, "thick"]] as const;

export function MarkupToggle() {
  const { t } = useTranslation();
  const markup = usePageMarkup();
  if (!markup) return null;
  const label = t("reader.markup.toggle");

  return (
    <Button
      type="button"
      variant="subtle"
      size="sm"
      data-testid="markup-toggle"
      title={label}
      aria-label={label}
      aria-expanded={markup.open}
      aria-pressed={markup.open}
      className={cn(
        "gap-1.5 px-2.5 text-xs",
        markup.open && "bg-primary/15 ring-1 ring-primary/40 hover:bg-primary/20",
      )}
      onClick={() => markup.setOpen(!markup.open)}
    >
      <PenLine aria-hidden="true" />
      {label}
    </Button>
  );
}

function MarkupButton({ id, label, pressed, disabled, onClick, children }: {
  id: string;
  label: string;
  pressed?: boolean;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      data-testid={`markup-${id}`}
      title={label}
      aria-label={label}
      aria-pressed={pressed}
      tabIndex={pressed === false ? -1 : 0}
      disabled={disabled}
      onClick={onClick}
      className={cn(
        "inline-flex size-6 shrink-0 items-center justify-center rounded-md transition-colors",
        "@min-[640px]/document:size-7 @min-[740px]/document:size-8 [&_svg]:size-4",
        "focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring disabled:opacity-35",
        pressed
          ? "bg-primary/14 text-primary-text ring-1 ring-primary/30 ring-inset"
          : "text-foreground/80 enabled:hover:bg-foreground/7 enabled:hover:text-foreground",
      )}
    >
      {children}
    </button>
  );
}

// Tab visits each selection group once. Arrow keys stay local instead of turning pages.
function navigateToolbar(event: KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled"));
  const index = buttons.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.key === "Home") buttons[0].focus();
  else if (event.key === "End") buttons[buttons.length - 1].focus();
  else {
    const delta = event.key === "ArrowLeft" ? -1 : 1;
    buttons[(index + delta + buttons.length) % buttons.length].focus();
  }
}

export function MarkupToolbar() {
  const { t } = useTranslation();
  const markup = usePageMarkup();
  if (!markup?.open) return null;
  const {
    tool, setTool, color, setColor, width, setWidth, canUndo, canRedo, undo, redo,
    saving, saved, openList, setOpen,
  } = markup;
  const status = saving ? t("reader.markup.saving") : saved ? t("reader.markup.saved") : "";

  return (
    <div
      role="toolbar"
      data-testid="markup-toolbar"
      aria-label={t("reader.markup.toolbar")}
      onKeyDown={navigateToolbar}
      className="ks-glass-dense flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b border-border px-2 py-1 @min-[740px]/document:px-3"
    >
      <div className="flex flex-wrap items-center">
        {tools.map(([id, Icon]) => (
          <MarkupButton
            key={id}
            id={id}
            label={t(`reader.markup.${id}`)}
            pressed={tool === id}
            onClick={() => setTool(id)}
          >
            <Icon aria-hidden="true" />
          </MarkupButton>
        ))}
      </div>
      <div className="flex items-center @min-[640px]/document:border-l @min-[640px]/document:pl-2">
        {ANNOTATION_COLORS.map((choice) => (
          <MarkupButton
            key={choice}
            id={`color-${choice}`}
            label={t(`reader.annotations.colors.${choice}`)}
            pressed={color === choice}
            onClick={() => setColor(choice)}
          >
            <span
              aria-hidden="true"
              className={cn(
                "size-3 rounded-full border border-foreground/15",
                color === choice && "outline-1 outline-offset-2 outline-foreground",
              )}
              style={{ backgroundColor: MARKUP_COLORS[choice] }}
            />
          </MarkupButton>
        ))}
      </div>
      <div className="flex items-center">
        {widths.map(([value, name]) => (
          <MarkupButton
            key={value}
            id={`width-${value}`}
            label={t(`reader.markup.${name}`)}
            pressed={width === value}
            onClick={() => setWidth(value)}
          >
            <span aria-hidden="true" className="w-4 rounded-full bg-current" style={{ height: value * 2 - 1 }} />
          </MarkupButton>
        ))}
      </div>
      <div className="ml-auto flex items-center">
        <span
          role="status"
          title={status || undefined}
          className="inline-flex w-5 items-center gap-1 text-xs text-muted-foreground @min-[840px]/document:w-20"
        >
          {saving ? (
            <Loader2 aria-hidden="true" className="size-3.5 motion-safe:animate-spin" />
          ) : saved && (
            <Check aria-hidden="true" className="size-3.5" />
          )}
          <span className="sr-only @min-[840px]/document:not-sr-only">{status}</span>
        </span>
        <MarkupButton id="undo" label={t("reader.markup.undo")} disabled={!canUndo} onClick={undo}>
          <Undo2 aria-hidden="true" />
        </MarkupButton>
        <MarkupButton id="redo" label={t("reader.markup.redo")} disabled={!canRedo} onClick={redo}>
          <Redo2 aria-hidden="true" />
        </MarkupButton>
        <MarkupButton id="list" label={t("reader.markup.list")} onClick={openList}>
          <List aria-hidden="true" />
        </MarkupButton>
        <MarkupButton id="close" label={t("reader.markup.close")} onClick={() => setOpen(false)}>
          <X aria-hidden="true" />
        </MarkupButton>
      </div>
    </div>
  );
}
