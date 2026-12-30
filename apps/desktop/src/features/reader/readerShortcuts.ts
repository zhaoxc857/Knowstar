/** Window-level reader shortcuts must defer to the active editor or overlay. */
export function readerOwnsKey(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.altKey) return false;
  if (event.target instanceof Element && event.target.closest(
    "[data-quick-note-window], [data-pinned-figure], [data-quick-note-rail], [role=menu], [role=listbox]",
  )) return false;
  return !document.querySelector('dialog[open], [role="dialog"], [role="alertdialog"], [data-quick-note-capture]');
}

export function isPageArrow(event: KeyboardEvent) {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return false;
  if (event.ctrlKey || event.metaKey || event.shiftKey) return false;
  if (event.target instanceof Element && event.target.closest(
    'input, textarea, select, [contenteditable]:not([contenteditable=false]), [role=slider], [role=separator]',
  )) return false;
  return readerOwnsKey(event);
}
