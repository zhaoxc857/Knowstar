import {
  useEffect, useLayoutEffect, useRef, useState,
  type CSSProperties, type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronDown, GripHorizontal, LayoutGrid, Minus, Pencil, RotateCcw, Scaling, SlidersHorizontal } from "lucide-react";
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

function useDesktopSize(visible: string) {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(1120);
  const [heights, setHeights] = useState<Partial<Record<TileId, number>>>({});
  useLayoutEffect(() => {
    const root = ref.current!;
    const observer = new ResizeObserver(entries => {
      const next: Partial<Record<TileId, number>> = {};
      for (const entry of entries) {
        const node = entry.target as HTMLElement;
        if (node === root) {
          if (node.clientWidth) setWidth(node.clientWidth);
        } else if (node.offsetHeight) {
          next[node.dataset.measure as TileId] = node.offsetHeight;
        }
      }
      if (Object.keys(next).length) setHeights(prev => ({ ...prev, ...next }));
    });
    observer.observe(root);
    root.querySelectorAll("[data-measure]").forEach(node => observer.observe(node, { box: "border-box" }));
    return () => observer.disconnect();
  }, [visible]);
  return { ref, width, heights };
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
  const { ref, width, heights } = useDesktopSize(visible.join(","));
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
    <div className={cn("@container/widgets min-w-0 space-y-4", simple && "mx-auto max-w-3xl")}>
      <div className={cn("z-30 flex flex-wrap items-center gap-1", editing ? "ks-glass-dense sticky top-1 rounded-2xl border p-1" : "relative")}>
        {editing ? (
          <span className="px-2 text-xs text-muted-foreground">{t("home.bento.editHint")}</span>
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
            <div key={id} data-measure={id} inert={editing} className={simple ? "relative z-20 min-w-0" : "absolute z-20"}
              style={simple ? undefined : { left, top, width }}>
              {content.hero}
            </div>
          );
          return (
            <div key={id} data-testid={`home-widget-${id}`}
              className={cn("min-w-0 rounded-[20px]", !simple && "absolute", editing && "outline outline-primary/35",
                preview?.placements[0]?.id === id && "z-10 ring-2 ring-primary")}
              style={{
                ...(!simple && { left, top, width, height }),
                "--widget-background": (layout.opacity[id] ?? DEFAULT_OPACITY) / 100,
                "--widget-opacity": (layout.widgetOpacity?.[id] ?? 100) / 100,
              } as CSSProperties}>
              <div className="ks-home-widget h-full rounded-[inherit]" inert={editing}>
                <div className="h-full overflow-x-hidden overflow-y-auto rounded-[inherit]">
                  <div data-measure={id} className="px-4 py-3.5">{content[id]}</div>
                </div>
              </div>
              {editing && (
                <>
                  <button type="button" data-testid={`home-widget-move-${id}`}
                    className="absolute inset-0 flex touch-none cursor-grab items-start justify-center rounded-[inherit] focus-visible:outline-2 focus-visible:outline-ring active:cursor-grabbing"
                    {...handlers(id, tile, "move", label(id))}>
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
                    {...handlers(id, tile, "resize", label(id))}>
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
