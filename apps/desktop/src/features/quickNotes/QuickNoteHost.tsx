import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { GripVertical, Minus, PanelRightOpen, PictureInPicture2, StickyNote } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { MIN_DOCK_HEIGHT, useNoteWorkspace } from "./quickNoteLayout";
import { useQuickNoteWindow } from "./quickNoteWindow";
import { useQuickNoteGestures } from "./useQuickNoteGestures";
import { PaperColors, paperStyle, useNotePaper } from "./NotePaper";

export function QuickNoteToggle({ dirty }: { dirty: boolean }) {
  const { t } = useTranslation();
  const { mode, open, minimize } = useQuickNoteWindow();
  const visible = mode !== "minimized";
  const label = t("quickNoteWindow.toggle") + (dirty ? " · " + t("quickNoteWindow.unsaved") : "");
  return (
    <Button
      type="button"
      size="sm"
      variant={visible ? "secondary" : "ghost"}
      className="relative shrink-0"
      data-testid="quick-note-toggle"
      data-quick-note-toggle
      title={label + " (" + (/Mac/.test(navigator.platform) ? "⌘" : "Ctrl") + "+Shift+N)"}
      aria-label={label}
      aria-keyshortcuts="Control+Shift+N Meta+Shift+N"
      aria-expanded={visible}
      onClick={visible ? minimize : open}
    >
      <StickyNote className="size-4" />
      <span className="hidden @min-[680px]/reader:inline">{t("quickNoteWindow.toggle")}</span>
      {dirty && <span data-testid="quick-note-dirty" className="absolute right-1 top-1 size-1.5 rounded-full bg-amber-500" />}
    </Button>
  );
}

interface HostProps {
  materialId: string;
  onMinimize?: () => void;
  children: ReactNode;
}

function popupOpen() {
  return !!document.querySelector(
    '[role="dialog"], [role="alertdialog"], [aria-modal="true"], [role="menu"], [role="listbox"], dialog[open], [data-quick-note-capture]',
  );
}

function useWindowFocus(visible: boolean, onMinimize: HostProps["onMinimize"]) {
  const panel = useRef<HTMLElement>(null);
  const previous = useRef<HTMLElement | null>(null);
  const focusEditor = useRef(false);
  const wasOpen = useRef(false);
  const minimized = useEffectEvent(() => onMinimize?.());

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || event.altKey || !event.shiftKey ||
          !(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== "n" || popupOpen()) return;
      event.preventDefault();
      if (event.repeat) return;
      const state = useQuickNoteWindow.getState();
      if (state.mode === "minimized") {
        focusEditor.current = true;
        state.open();
      } else state.minimize();
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, []);

  useLayoutEffect(() => {
    const node = panel.current;
    if (!visible) {
      if (wasOpen.current) {
        minimized();
        if (node?.contains(document.activeElement) || document.activeElement === document.body) {
          const fallback = document.querySelector<HTMLElement>("[data-quick-note-toggle]");
          (previous.current?.isConnected && previous.current !== document.body ? previous.current : fallback)
            ?.focus({ preventScroll: true });
        }
      }
      wasOpen.current = false;
      return;
    }
    wasOpen.current = true;
    previous.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!node || !focusEditor.current) return;
    focusEditor.current = false;
    // A cold note may only mount its editor after an asynchronous read.
    const observer = new MutationObserver(focusWhenReady);
    function focusWhenReady() {
      if (document.activeElement !== previous.current || popupOpen()) {
        observer.disconnect();
        return;
      }
      const edit = node?.querySelector<HTMLButtonElement>("[data-quick-note-edit]");
      if (edit) {
        edit.click();
        return;
      }
      const editor = node?.querySelector<HTMLElement>("[data-quick-note-editor]:not(:disabled), textarea:not(:disabled)");
      if (editor) {
        observer.disconnect();
        editor.focus({ preventScroll: true });
      }
    }
    observer.observe(node, { childList: true, subtree: true, attributes: true, attributeFilter: ["disabled", "data-quick-note-edit"] });
    focusWhenReady();
    return () => observer.disconnect();
  }, [visible]);
  return panel;
}

export function QuickNoteHost({ materialId, children, onMinimize }: HostProps) {
  const { t } = useTranslation();
  const { mode, lastMode, dock, float, minimize, rect: placed } = useQuickNoteWindow();
  const visible = mode !== "minimized";
  const docked = lastMode === "docked";
  const panel = useWindowFocus(visible, onMinimize);
  const [loaded, setLoaded] = useState<string | null>(null);
  const workspace = useNoteWorkspace(visible);
  const paper = useNotePaper(materialId);
  const { rect, dock: layout, handlers } = useQuickNoteGestures(workspace);
  if (visible && loaded !== materialId) setLoaded(materialId);
  if (!visible && loaded !== materialId) return null;
  const title = t("quickNoteWindow.title");
  const switchLabel = t(docked ? "quickNoteWindow.float" : "quickNoteWindow.dock");
  const move = t("quickNoteWindow.move");
  const temporary = docked && !layout.reserve;
  const splitLabel = t("quickNoteWindow.split");
  const sizeLabel = t("quickNoteWindow.resize");

  // Only spacers are inserted in the rail. The editor's portal and subtree
  // stay in place during every mode switch, preserving selection and undo.
  return (
    <>
      {visible && !docked && !placed && workspace.floatSpace && createPortal(
        <div aria-hidden="true" style={{ height: workspace.floatSpace.height }} />,
        workspace.floatSpace.target,
      )}
      {visible && docked && layout.reserve && workspace.rail && createPortal(
        <div
          data-testid="quick-note-dock-space"
          aria-hidden="true"
          className="order-last shrink-0"
          style={{ height: rect.height, width: layout.split ? undefined : rect.width }}
        />,
        workspace.rail,
      )}
      {createPortal(
        <section
          ref={panel}
          data-testid="quick-note-window"
          data-quick-note-window
          data-mode={mode}
          data-paper={paper.color}
          aria-label={title}
          hidden={!visible}
          inert={!visible}
          style={{ ...rect, ...paperStyle(paper) }}
          onKeyDown={event => {
            // Do not send editor movements or find commands to the PDF/slide viewer.
            if (event.key.startsWith("Arrow") || ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f")) {
              event.stopPropagation();
            }
            if (event.key !== "Escape") return;
            if (popupOpen()) return;
            event.stopPropagation();
            if (event.defaultPrevented || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
            event.preventDefault();
            minimize();
          }}
          className={cn(
            "ks-note-paper fixed z-[25] flex-col overflow-hidden",
            visible && "flex",
          )}
        >
          {docked && layout.split && (
            <div
              data-testid="quick-note-splitter"
              role="separator"
              aria-orientation="horizontal"
              aria-label={splitLabel}
              aria-valuemin={MIN_DOCK_HEIGHT}
              aria-valuemax={workspace.maxDock}
              aria-valuenow={rect.height}
              tabIndex={0}
              title={splitLabel}
              className="group absolute inset-x-0 top-0 z-10 flex h-2 cursor-row-resize touch-none justify-center outline-none focus-visible:bg-primary/20"
              {...handlers("split")}
            >
              <span className="mt-0.5 h-0.5 w-9 rounded-full bg-muted-foreground/40 group-hover:bg-primary" />
            </div>
          )}
          <header className="ks-paper-band flex h-9 shrink-0 select-none items-center gap-1 px-1.5">
            <div
              data-testid="quick-note-title"
              role="group"
              aria-label={docked ? title : move}
              title={docked ? title : move}
              className={cn("flex h-full min-w-0 flex-1 items-center gap-1.5 rounded-md pl-1 text-xs font-medium",
                !docked && "cursor-grab touch-none active:cursor-grabbing focus-visible:ring-2 focus-visible:ring-inset")}
              {...(!docked && { tabIndex: 0, ...handlers("move") })}
            >
              {!docked && <GripVertical className="size-3 shrink-0 text-muted-foreground" />}
              <span className="truncate">{t("quickNoteWindow.toggle")}</span>
              {temporary && (
                <span className="truncate text-[11px] font-normal text-muted-foreground">
                  {t("quickNoteWindow.temporary")}
                </span>
              )}
            </div>
            <PaperColors key={materialId} materialId={materialId} />
            <Button
              type="button" variant="ghost" size="icon" className="size-7 shrink-0"
              title={switchLabel} aria-label={switchLabel}
              data-testid={docked ? "quick-note-float" : "quick-note-dock"}
              onClick={docked ? float : dock}
            >
              {docked ? <PictureInPicture2 /> : <PanelRightOpen />}
            </Button>
            <Button
              type="button" variant="ghost" size="icon" className="size-7 shrink-0"
              title={t("quickNoteWindow.minimize") + " (Esc)"} aria-label={t("quickNoteWindow.minimize")}
              data-testid="quick-note-minimize"
              onClick={minimize}
            >
              <Minus />
            </Button>
          </header>
          <div key={materialId} className="ks-paper-body min-h-0 flex-1">{children}</div>
          {!docked && (
            <div
              tabIndex={0}
              data-testid="quick-note-resize"
              role="group"
              aria-label={sizeLabel}
              title={sizeLabel}
              className="ks-paper-fold absolute bottom-0 right-0 size-5 cursor-nwse-resize touch-none"
              {...handlers("resize")}
            />
          )}
        </section>,
        document.body,
      )}
    </>
  );
}
