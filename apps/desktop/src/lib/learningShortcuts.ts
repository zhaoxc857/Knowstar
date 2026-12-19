/**
 * Conflict-Free Keyboard Guardrail for Learning-Side Active Recall (`ReviewPanel`, `QuizRunner`).
 */

export interface ShortcutGuardOptions {
  /**
   * When `false` (default), global learning shortcuts are suppressed whenever any modal dialog
   * overlay (`[role="dialog"][aria-modal="true"]`) is open in the document.
   */
  allowInModal?: boolean;
}

const EDITABLE_SELECTOR =
  'input, textarea, select, [contenteditable="true"], [contenteditable=""], [contenteditable="plaintext-only"]';

const INTERACTIVE_CONTROL_SELECTOR = 'button, a, summary, [role="button"]';

const OPEN_MODAL_SELECTOR =
  '[role="dialog"][aria-modal="true"]:not([hidden]):not([aria-hidden="true"])';

function resolveElement(target: EventTarget | null): Element | null {
  if (!target) return null;
  if (target instanceof Element) return target;
  if (typeof document !== "undefined" && target === document) {
    return document.activeElement;
  }
  if (target instanceof Node) return target.parentElement;
  return typeof document !== "undefined" ? document.activeElement : null;
}

/**
 * Returns `true` when IME composition is active (`isComposing` or legacy `keyCode === 229`).
 */
export function isImeComposing(
  e: Pick<KeyboardEvent, "isComposing" | "keyCode">,
): boolean {
  return Boolean(e.isComposing) || e.keyCode === 229;
}

/**
 * Returns `true` if `target` (or an ancestor) is a form/text-editable element
 * (`INPUT`, `TEXTAREA`, `SELECT`, or `contentEditable`).
 */
export function isEditableTarget(target: EventTarget | null): boolean {
  const el = resolveElement(target);
  if (!el) return false;
  if (el instanceof HTMLElement && el.isContentEditable) return true;
  const tag = el.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return el.closest(EDITABLE_SELECTOR) !== null;
}

/**
 * Returns `true` if `target` (or an ancestor) is an interactive control
 * (`<button>`, `<a>`, `<summary>`, or `[role="button"]`), preventing `Enter` / `Space`
 * from double-firing global shortcuts when a button or link holds focus.
 */
export function isInteractiveControlTarget(target: EventTarget | null): boolean {
  const el = resolveElement(target);
  if (!el) return false;
  return el.closest(INTERACTIVE_CONTROL_SELECTOR) !== null;
}

/**
 * Returns `true` if any modal dialog overlay (`[role="dialog"][aria-modal="true"]`) is open.
 */
export function hasOpenModalDialog(): boolean {
  if (typeof document === "undefined") return false;
  return document.querySelector(OPEN_MODAL_SELECTOR) !== null;
}

/**
 * Returns `true` if a global learning keyboard shortcut must be suppressed for `e`:
 * - `e.defaultPrevented` is already `true`
 * - IME composition is active (`e.isComposing` or `e.keyCode === 229`)
 * - Any command/system modifier (`ctrlKey`, `metaKey`, `altKey`) is pressed
 * - `e.target` or `document.activeElement` is an editable target (`INPUT`, `TEXTAREA`, `SELECT`, `contentEditable`)
 * - An open `[role="dialog"][aria-modal="true"]` modal overlay is mounted (unless `opts?.allowInModal`)
 */
export function isShortcutBlocked(
  e: KeyboardEvent,
  opts?: ShortcutGuardOptions,
): boolean {
  if (e.defaultPrevented || isImeComposing(e) || e.ctrlKey || e.metaKey || e.altKey) {
    return true;
  }

  const activeElement = typeof document !== "undefined" ? document.activeElement : null;
  if (isEditableTarget(e.target) || isEditableTarget(activeElement)) {
    return true;
  }

  if (!opts?.allowInModal && hasOpenModalDialog()) {
    return true;
  }

  return false;
}
