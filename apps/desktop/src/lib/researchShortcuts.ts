export interface ResearchKeyEventLike {
  key: string;
  code?: string;
  isComposing?: boolean;
  keyCode?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  defaultPrevented?: boolean;
  target?: EventTarget | null;
  nativeEvent?: {
    isComposing?: boolean;
    keyCode?: number;
  };
}

export interface ResearchShortcutGuardOptions {
  /** Allow the shortcut to fire when an input, textarea, select, or contenteditable is focused. */
  allowInEditable?: boolean;
  /** Allow the shortcut to fire while an aria-modal dialog overlay is open in the DOM. */
  allowInModal?: boolean;
  /** Allow Ctrl/Cmd modifier shortcuts (still blocks Alt+* and global Ctrl/Cmd+K Spotlight). */
  allowModKey?: boolean;
}

const EDITABLE_SELECTOR =
  "input, textarea, select, [contenteditable='true'], [contenteditable=''], [role='textbox'], [role='combobox'], [role='searchbox']";

const MODAL_OVERLAY_SELECTOR =
  "[role='dialog'][aria-modal='true'], [role='alertdialog'][aria-modal='true'], [data-ks-modal-open='true']";

export function isResearchImeComposing(event: ResearchKeyEventLike): boolean {
  return Boolean(
    event.isComposing ||
      event.nativeEvent?.isComposing ||
      event.keyCode === 229 ||
      event.nativeEvent?.keyCode === 229 ||
      event.key === "Process",
  );
}

export function isModKey(
  event: Pick<ResearchKeyEventLike, "ctrlKey" | "metaKey" | "altKey">,
): boolean {
  return Boolean((event.metaKey || event.ctrlKey) && !event.altKey);
}

export function isResearchEditableTarget(target: EventTarget | null | undefined): boolean {
  if (!target || typeof target !== "object") {
    return false;
  }
  const el = target as {
    tagName?: unknown;
    isContentEditable?: unknown;
    getAttribute?: (name: string) => string | null;
    closest?: (selector: string) => Element | null;
  };

  if (el.isContentEditable === true) {
    return true;
  }

  if (typeof el.tagName === "string") {
    const tag = el.tagName.toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
      return true;
    }
  }

  if (typeof el.getAttribute === "function") {
    const ce = el.getAttribute("contenteditable");
    if (ce === "" || ce === "true") {
      return true;
    }
    const role = el.getAttribute("role");
    if (role === "textbox" || role === "combobox" || role === "searchbox") {
      return true;
    }
  }

  if (typeof el.closest === "function" && el.closest(EDITABLE_SELECTOR)) {
    return true;
  }

  return false;
}

export function hasOpenModalOverlay(root?: ParentNode | null): boolean {
  const scope = root ?? (typeof document !== "undefined" ? document : null);
  if (!scope) {
    return false;
  }
  return scope.querySelector(MODAL_OVERLAY_SELECTOR) !== null;
}

export function isResearchShortcutBlocked(
  event: ResearchKeyEventLike,
  opts: ResearchShortcutGuardOptions = {},
): boolean {
  if (event.defaultPrevented || isResearchImeComposing(event)) {
    return true;
  }

  if (event.altKey) {
    return true;
  }

  const hasCtrlOrMeta = Boolean(event.ctrlKey || event.metaKey);
  if (hasCtrlOrMeta && event.key.toLowerCase() === "k") {
    return true;
  }

  if (hasCtrlOrMeta && !opts.allowModKey) {
    return true;
  }

  if (!opts.allowInModal && hasOpenModalOverlay()) {
    return true;
  }

  if (!opts.allowInEditable && isResearchEditableTarget(event.target)) {
    return true;
  }

  return false;
}
