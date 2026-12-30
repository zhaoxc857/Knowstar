import { useState } from "react";

// Only explicit choices are saved. Resizing and temporary reveals never overwrite them.
export function usePanelOpen(panel: string, initial = false) {
  const key = `knowstar.panel.${panel}`;
  const [open, setOpen] = useState(() => {
    try {
      const stored = localStorage.getItem(key);
      if (stored === "1" || stored === "0") return stored === "1";
    } catch {
      // WebView storage may be disabled.
    }
    return initial;
  });

  function change(next: boolean, remember = true) {
    setOpen(next);
    if (!remember) return;
    try {
      localStorage.setItem(key, next ? "1" : "0");
    } catch {
      // Keep the current session usable even when the preference cannot be saved.
    }
  }

  return [open, change] as const;
}
