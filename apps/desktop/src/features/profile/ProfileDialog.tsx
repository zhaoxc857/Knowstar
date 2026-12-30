import { useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function ProfileDialog({ title, children, footer, close, drawer, pending, confirming }: {
  title: string; children: ReactNode; footer?: ReactNode; close: () => void;
  drawer?: boolean; pending?: boolean; confirming?: boolean;
}) {
  const { t } = useTranslation();
  const id = useId();
  const panel = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const original = document.activeElement;
    const root = confirming ? document.querySelector<HTMLElement>('[role="dialog"][aria-modal="true"]:not([aria-hidden])') : panel.current;
    const controls = () => Array.from(root?.querySelectorAll<HTMLElement>(
      'input:enabled:not([type="hidden"]), textarea:enabled, button:enabled, select:enabled, a[href]',
    ) ?? []).filter(element => element.tabIndex >= 0);
    (controls()[0] ?? root)?.focus({ preventScroll: true });
    function trap(event: KeyboardEvent) {
      if (event.key !== "Tab") return;
      const buttons = controls();
      const first = buttons.at(0), last = buttons.at(-1);
      if (!first || !last) return event.preventDefault();
      if (!root?.contains(document.activeElement) || document.activeElement === (event.shiftKey ? first : last)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      }
    }
    document.addEventListener("keydown", trap);
    return () => {
      document.removeEventListener("keydown", trap);
      if (original instanceof HTMLElement) original.focus({ preventScroll: true });
    };
  }, [confirming]);

  return createPortal(
    <div className={cn("ks-glass-backdrop fixed inset-0 z-50 flex", drawer ? "justify-end" : "items-center justify-center p-4")}
      onClick={event => { if (event.target === event.currentTarget && !pending && !confirming) close(); }}>
      <div role="dialog" aria-labelledby={id} aria-modal="true" ref={panel} tabIndex={-1}
        aria-hidden={confirming || undefined}
        onKeyDown={event => {
          if (event.key === "Escape" && !event.nativeEvent.isComposing && !confirming) {
            event.preventDefault();
            event.stopPropagation();
            if (!pending) close();
          }
        }}
        className={cn("ks-glass-dense flex max-h-full min-w-0 flex-col border text-sm",
          drawer ? "w-full max-w-xl border-y-0 border-r-0" : "w-full max-w-lg rounded-2xl")}>
        <div className="flex items-center justify-between gap-2 border-b border-border px-5 py-3">
          <h2 id={id} className="text-base font-semibold">{title}</h2>
          <Button aria-label={t("common.close")} size="icon" variant="ghost" type="button"
            disabled={pending} onClick={close}><X /></Button>
        </div>
        <div className="min-h-0 space-y-4 overflow-auto overscroll-contain p-5 [overflow-wrap:anywhere]">
          {children}
        </div>
        {footer && <div className="flex flex-wrap justify-end gap-2 border-t border-border px-5 py-3">{footer}</div>}
      </div>
    </div>, document.body,
  );
}

export function Alert({ children }: { children: ReactNode }) {
  return <p role="alert" className="rounded-lg border border-destructive/25 bg-destructive/5 p-3 text-sm">{children}</p>;
}
