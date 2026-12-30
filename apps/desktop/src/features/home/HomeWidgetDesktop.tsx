import {
  useCallback, useEffect, useLayoutEffect, useRef, useState,
  type CSSProperties, type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronDown, GripHorizontal, LayoutGrid, Minus, Pencil, RotateCcw, Scaling, SlidersHorizontal, Undo2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { usePanelOpen } from "@/lib/usePanelOpen";
import {
  BENTO_WIDGET_IDS, resetBentoWidgets, toggleBentoWidget, useUiStyleStore, type BentoWidgetId,
} from "@/stores/uiStyleStore";
import {
  arrangeHome, DEFAULT_OPACITY, HOME_LAYOUT_KEY, readHomeLayout,
  type HomeLayout, type TileId,
} from "./homeWidgetLayout";
import { useWidgetGestures } from "./useWidgetGestures";
import "./homeWidgets.css";

interface DesktopProps {
  simple?: boolean;
  onToggleSimple?: () => void;
  hasTasks?: boolean;
  content: Record<TileId, ReactNode>;
  resume?: ReactNode;
  idle?: Partial<Record<BentoWidgetId, boolean>>;
  label: (id: BentoWidgetId) => string;
  dueReviews: ReactNode;
  shortcuts: (expand: () => void) => ReactNode;
  showCompletion: boolean;
}

const tool = "inline-flex min-h-8 items-center justify-center gap-1.5 rounded-lg px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground";
const handle = "absolute z-10 flex touch-none items-center justify-center rounded-full border border-primary/25 bg-background text-primary-text shadow-sm hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring";

function WidgetSettings({ widgets, label, layout, save, expand, compact, setCompact, collapsed }: {
  widgets: BentoWidgetId[];
  compact: boolean;
  setCompact: (next: boolean) => void;
  collapsed: BentoWidgetId[];
  label: DesktopProps["label"];
  layout: HomeLayout;
  save: (next: HomeLayout) => void;
  expand: () => void;
}) {
  const { t } = useTranslation();
  const { enabledWidgets } = useUiStyleStore();
  const [overall, setOverall] = useState(false);
  const field = overall ? "widgetOpacity" : "opacity";
  return (
    <div data-testid="home-bento-customize-popover"
      className="ks-glass-dense absolute right-0 top-full mt-2 max-h-[65vh] w-[min(22rem,96cqw)] space-y-1 overflow-y-auto rounded-2xl border p-3 text-xs">
      <label className="mb-2 flex cursor-pointer items-center gap-2 border-b border-foreground/10 px-1.5 pb-3 font-medium">
        <input type="checkbox" data-testid="home-auto-hide-empty" checked={compact}
          className="size-4 shrink-0 accent-primary" onChange={event => setCompact(event.target.checked)} />
        {t("home.resume.hideEmpty")}
      </label>
      <div className="flex flex-wrap items-center justify-between gap-1 px-1.5 pb-2 font-medium">
        <span>{t("home.bento.enabled")}</span>
        <div className="flex items-center gap-2">
          {t("home.bento.opacity")}
          <div className="flex rounded-lg bg-foreground/6 p-0.5">
            {(["background", "whole"] as const).map(mode => {
              const selected = overall === (mode === "whole");
              return (
                <button key={mode} type="button" aria-pressed={selected}
                  className={cn("rounded-md px-2 py-1 text-muted-foreground", selected && "bg-background text-primary-text shadow-xs")}
                  onClick={() => setOverall(mode === "whole")}>
                  {t(`home.bento.${mode}`)}
                </button>
              );
            })}
          </div>
        </div>
      </div>
      {widgets.map(id => {
        const value = layout[field]?.[id] ?? (overall ? 100 : DEFAULT_OPACITY);
        return (
          <div key={id} className="flex min-h-9 items-center justify-between gap-2 rounded-lg px-1.5 hover:bg-accent/50">
            <label className="flex min-w-0 cursor-pointer items-center gap-2 font-medium">
              <input type="checkbox" data-testid={`home-widget-toggle-${id}`}
                className="size-4 shrink-0 accent-primary" checked={enabledWidgets[id]}
                onChange={() => {
                  toggleBentoWidget(id);
                  if (!enabledWidgets[id] && isOverviewWidget(id)) expand();
                }} />
              {label(id)}
              {collapsed.includes(id) && <span className="text-muted-foreground">{t("home.resume.hidden")}</span>}
            </label>
            <label className="flex w-[48%] shrink-0 items-center gap-1.5 tabular-nums">
              <input type="range" min={overall ? 10 : 0} max={100} value={value}
                data-testid={`home-widget-opacity-${id}`}
                aria-label={t(overall ? "home.bento.wholeOpacityFor" : "home.bento.opacityFor", { name: label(id) })}
                aria-valuetext={`${value}%`}
                className="h-7 min-w-0 flex-1 cursor-pointer accent-primary disabled:cursor-default disabled:opacity-40"
                disabled={!enabledWidgets[id]}
                onChange={event => {
                  save({ ...layout, [field]: { ...layout[field], [id]: event.target.valueAsNumber } });
                  if (isOverviewWidget(id)) expand();
                }} />
              <span className="w-9 text-right">{value}%</span>
            </label>
          </div>
        );
      })}
      <div className="border-t border-foreground/10 pt-2">
        <button type="button" data-testid="home-bento-reset-btn" className={cn(tool, "w-full")}
          onClick={() => {
            resetBentoWidgets();
            setCompact(true);
            save({ placements: [], opacity: {} });
            expand();
          }}>
          <RotateCcw className="size-3.5" />{t("home.bento.resetWidgets")}
        </button>
      </div>
    </div>
  );
}

function isOverviewWidget(id: BentoWidgetId) {
  return id !== "todayTasks" && id !== "studyPlans";
}

function useDesktopSize(visible: string, content: DesktopProps["content"]) {
  const ref = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<{ width: number; heights: Partial<Record<TileId, number>> }>(
    { width: 1120, heights: {} },
  );
  const measure = useCallback(() => {
    const root = ref.current;
    if (!root?.clientWidth) return;
    const width = root.clientWidth;
    const heights: Partial<Record<TileId, number>> = {};
    root.querySelectorAll<HTMLElement>("[data-measure]").forEach(node => {
      const height = Math.ceil(node.getBoundingClientRect().height);
      if (height) heights[node.dataset.measure as TileId] = height;
    });
    setSize(prev => prev.width === width &&
      (Object.keys(heights) as TileId[]).every(id => heights[id] === prev.heights[id])
      ? prev : { width, heights });
  }, []);

  // Task and plan data arrive after the first render. Fit the cards before
  // paint, then observe font, sidebar and nested content changes as well.
  useLayoutEffect(measure, [measure, visible, content, size.width]);
  useLayoutEffect(() => {
    const root = ref.current!;
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    root.querySelectorAll("[data-measure]").forEach(node => observer.observe(node, { box: "border-box" }));
    return () => observer.disconnect();
  }, [visible, measure]);
  return { ref, ...size };
}

export function HomeWidgetDesktop({
  content, label, dueReviews, shortcuts, showCompletion, resume, idle, simple = false, onToggleSimple, hasTasks,
}: DesktopProps) {
  const { t } = useTranslation();
  const { enabledWidgets, widgetStyle, pomodoro } = useUiStyleStore();
  // The global classic setting still starts with just tasks and plans. Changes
  // here affect Home only, never the course or plan pages' display mode.
  const bento = usePanelOpen("home.overview", true);
  const classic = usePanelOpen("home.classicOverview");
  const [overview, setOverview] = widgetStyle === "classic" ? classic : bento;
  const [layout, setLayout] = useState(readHomeLayout);
  const [undo, setUndo] = useState<HomeLayout["placements"][]>([]);
  const [compact, setCompact] = usePanelOpen("home.hideEmpty", true);
  const [layoutEditing, setEditing] = useState(false);
  const editing = layoutEditing && !simple;
  const [menu, setMenu] = useState(false);
  const manager = useRef<HTMLDivElement>(null);
  const expanded = overview || editing || (showCompletion && enabledWidgets.pomodoro);
  const widgets = BENTO_WIDGET_IDS.filter(id => content[id] != null);
  const available = widgets.filter(id => enabledWidgets[id]);
  const hasOverview = available.some(isOverviewWidget);
  const collapsed = compact && !editing ? available.filter(id => idle?.[id] &&
    !layout.placements.some(item => item.id === id) && layout.opacity[id] == null && layout.widgetOpacity?.[id] == null) : [];
  const visible: TileId[] = simple
    ? available.filter(id => (id === "todayTasks" && hasTasks) ||
      (id === "pomodoro" && (pomodoro.status !== "idle" || showCompletion)))
    : available.filter(id => !collapsed.includes(id) && (expanded || !isOverviewWidget(id)));
  if (content.hero) visible.unshift("hero");
  const { ref, width, heights } = useDesktopSize(visible.join(","), content);
  const { preview, handlers } = useWidgetGestures(ref, width, layout, (id, next) => {
    save(next);
    if (!overview && isOverviewWidget(id)) setOverview(true);
  });
  const active = preview ?? layout;
  const tiles = arrangeHome(width, visible, heights, active);
  const height = Math.max(0, ...tiles.map(tile => tile.top + tile.height));
  // Follow the visual reading order for Tab, but keep DOM order stable during pointer capture.
  const order = editing || simple ? visible : tiles.sort((a, b) => a.top - b.top || a.left - b.left).map(tile => tile.id);

  function save(next: HomeLayout) {
    if (editing && layout.placements !== next.placements) {
      setUndo(history => [...history.slice(-19), layout.placements]);
    }
    persist(next);
  }

  function persist(next: HomeLayout) {
    setLayout(next);
    try {
      localStorage.setItem(HOME_LAYOUT_KEY, JSON.stringify(next));
    } catch {
      // Keep the layout usable for the current session.
    }
  }

  useEffect(() => {
    if (!editing && !menu) return;
    function onKey(event: globalThis.KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (menu) {
        setMenu(false);
        manager.current?.querySelector("button")?.focus();
      } else setEditing(false);
    }
    function outside(event: globalThis.PointerEvent) {
      if (event.target instanceof Node && !manager.current?.contains(event.target)) setMenu(false);
    }
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", outside);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", outside);
    };
  }, [editing, menu]);

  return (
    <div className={cn("@container/widgets isolate min-w-0 space-y-4", simple && "mx-auto max-w-3xl")}>
      <div className={cn("z-30 flex flex-wrap items-center gap-1", editing ? "ks-glass-dense sticky top-1 rounded-2xl border p-1" : "relative")}>
        {editing ? (
          <div className="flex flex-wrap items-center gap-1">
            <button type="button" className={cn(tool, "disabled:opacity-45")} disabled={!undo.length}
              onClick={() => {
                persist({ ...layout, placements: undo[undo.length - 1] });
                setUndo(history => history.slice(0, -1));
              }}>
              <Undo2 className="size-3.5" />{t("home.bento.undo")}
            </button>
            <button type="button" className={cn(tool, "disabled:opacity-45")} disabled={!layout.placements.length}
              onClick={() => save({ ...layout, placements: [] })}>
              <LayoutGrid className="size-3.5" />{t("home.bento.arrange")}
            </button>
            <span className="hidden px-2 text-xs text-muted-foreground @min-[860px]/widgets:inline">{t("home.bento.editHint")}</span>
          </div>
        ) : !simple && hasOverview && (
          <>
            <button type="button" data-testid="home-overview-toggle" className={tool}
              aria-expanded={expanded} disabled={showCompletion && enabledWidgets.pomodoro}
              title={t(expanded ? "home.bento.collapse" : "home.bento.expand")}
              aria-label={t(expanded ? "home.bento.collapse" : "home.bento.expand")}
              onClick={() => setOverview(!overview)}>
              <LayoutGrid className="size-4" />
              {!expanded && t("home.bento.toolbarModeBento")}
              <ChevronDown className={cn("size-3.5", expanded && "rotate-180")} />
            </button>
            {enabledWidgets.todayPulse && dueReviews}
            {!expanded && shortcuts(() => setOverview(true))}
          </>
        )}
        <div className="relative ml-auto flex items-center gap-1">
          {onToggleSimple && (
            <button type="button" className={cn(tool, simple && "bg-primary/10 text-primary-text")}
              data-testid="home-simple-toggle" aria-pressed={simple}
              onClick={() => { setMenu(false); onToggleSimple(); }}>
              <LayoutGrid className="size-3.5" aria-hidden="true" />
              {t(simple ? "home.resume.restoreLayout" : "home.resume.simple")}
            </button>
          )}
          {!simple && <div ref={manager}>
            <button type="button" className={tool} data-testid="home-bento-customize-btn"
              aria-expanded={menu} onClick={() => setMenu(!menu)}>
              <SlidersHorizontal className="size-3.5" />
              {t("home.bento.customizeBtn")}
            </button>
            {menu && (
              <WidgetSettings widgets={widgets} label={label} layout={layout} save={save}
                compact={compact} setCompact={setCompact} collapsed={collapsed}
                expand={() => { if (!overview) setOverview(true); }} />
            )}
          </div>}
          {!simple && (editing || available.length > 0) && (
            <button type="button" data-testid="home-widget-edit" aria-pressed={editing}
              className={cn(tool, editing && "rounded-full bg-primary text-primary-foreground hover:bg-primary/90 hover:text-primary-foreground")}
              onClick={() => {
                setMenu(false);
                setUndo([]);
                setEditing(!editing);
              }}>
              {editing ? <Check className="size-3.5" /> : <Pencil className="size-3.5" />}
              {t(editing ? "home.bento.done" : "home.bento.edit")}
            </button>
          )}
        </div>
      </div>

      {resume}
      <div ref={ref} data-testid="home-widget-desktop"
        className={cn("relative min-w-0", editing && "ks-widget-editing", simple && "grid gap-4")}
        style={simple ? undefined : { height: height + (editing ? 160 : 0) }}>
        {order.map(id => {
          const tile = tiles.find(item => item.id === id)!;
          const { left, top, width, height } = tile;
          if (id === "hero") return (
            <div key={id} data-measure={id} inert={editing} className={simple ? "relative z-20 min-w-0" : "ks-home-tile absolute z-20"}
              style={simple ? undefined : { left, top, width }}>
              {content.hero}
            </div>
          );
          const preferred = active.placements.find(item => item.id === id)?.height;
          const dense = !simple && preferred != null && preferred < (id === "pomodoro" ? 190 : 105);
          return (
            <div key={id} data-testid={`home-widget-${id}`}
              className={cn("ks-home-tile min-w-0 rounded-[20px]", !simple && "absolute", editing && "outline outline-primary/35",
                preview?.placements[0]?.id === id && "ks-home-moving z-20 ring-2 ring-primary")}
              style={{
                ...(!simple && { left, top, width, height }),
                "--widget-background": (layout.opacity[id] ?? DEFAULT_OPACITY) / 100,
                "--widget-opacity": (layout.widgetOpacity?.[id] ?? 100) / 100,
              } as CSSProperties}>
              <div className={cn("ks-home-widget flex h-full rounded-[inherit]", dense && "ks-home-compact")} inert={editing}>
                <div data-measure={id} className={cn("w-full min-w-0 self-center px-4 py-3.5",
                  (id === "todayTasks" || id === "studyPlans") && "self-start",
                  dense && "px-3 py-2.5")}>
                  {content[id]}
                </div>
              </div>
              {editing && (
                <>
                  <button type="button" data-testid={`home-widget-move-${id}`}
                    className="absolute inset-0 flex touch-none cursor-grab items-start justify-center rounded-[inherit] focus-visible:outline-2 focus-visible:outline-ring active:cursor-grabbing"
                    {...handlers(id, tile, "move", label(id), tiles)}>
                    <GripHorizontal className="-mt-2.5 h-5 w-11 rounded-full border border-primary/25 bg-background text-primary-text shadow-sm" />
                  </button>
                  <button type="button" aria-label={t("home.bento.hide", { name: label(id) })}
                    title={t("home.bento.hide", { name: label(id) })}
                    className={cn(handle, "-top-2 -left-1 size-7")}
                    onClick={() => toggleBentoWidget(id)}>
                    <Minus className="size-4" />
                  </button>
                  <button type="button" data-testid={`home-widget-resize-${id}`}
                    className={cn(handle, "-right-1 -bottom-1 size-8 cursor-nwse-resize")}
                    {...handlers(id, tile, "resize", label(id), tiles)}>
                    <Scaling className="size-4" />
                  </button>
                </>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
