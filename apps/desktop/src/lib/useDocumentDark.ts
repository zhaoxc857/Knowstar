import { useEffect, useState } from "react";

export function useDocumentDark(themeOverride?: "light" | "dark"): boolean {
  const [docDark, setDocDark] = useState<boolean>(() => {
    if (typeof document === "undefined") return false;
    return document.documentElement.classList.contains("dark");
  });

  useEffect(() => {
    if (themeOverride || typeof document === "undefined") return;
    const el = document.documentElement;
    const sync = () => setDocDark(el.classList.contains("dark"));
    sync();

    const observer = new MutationObserver(sync);
    observer.observe(el, { attributes: true, attributeFilter: ["class"] });
    return () => observer.disconnect();
  }, [themeOverride]);

  if (themeOverride) return themeOverride === "dark";
  return docDark;
}
