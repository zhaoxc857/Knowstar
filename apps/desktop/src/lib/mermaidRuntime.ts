let mermaidSeq = 0;
let mermaidQueue: Promise<void> = Promise.resolve();

const MERMAID_SANDBOX_ID = "ks-mermaid-render-sandbox";

export function nextMermaidRenderId(prefix: string): string {
  mermaidSeq += 1;
  return `${prefix}_${mermaidSeq}`;
}

/**
 * Returns a reusable off-screen fixed container for `mermaid.render(id, code, container)`.
 * Keeping temporary SVG measurement nodes inside a fixed, layout-contained sandbox prevents
 * Mermaid from appending tall divs directly to `document.body`, which would otherwise flash
 * an outer document scrollbar or dirty `#root` layout.
 */
export function getMermaidSandboxContainer(): HTMLDivElement | undefined {
  if (typeof document === "undefined" || !document.body) return undefined;
  let el = document.getElementById(MERMAID_SANDBOX_ID) as HTMLDivElement | null;
  if (!el) {
    el = document.createElement("div");
    el.id = MERMAID_SANDBOX_ID;
    el.setAttribute("aria-hidden", "true");
    el.setAttribute("data-ks-mermaid-sandbox", "true");
    el.style.position = "fixed";
    el.style.top = "0";
    el.style.left = "-100000px";
    el.style.width = "1200px";
    el.style.height = "0";
    el.style.overflow = "hidden";
    el.style.visibility = "hidden";
    el.style.pointerEvents = "none";
    el.style.zIndex = "-1";
    el.style.contain = "layout style";
    document.body.appendChild(el);
  }
  return el;
}

export function clearMermaidSandboxContainer(): void {
  if (typeof document === "undefined") return;
  const el = document.getElementById(MERMAID_SANDBOX_ID);
  if (el) {
    el.innerHTML = "";
  }
}

export function cleanupMermaidTempNodes(renderId: string): void {
  if (typeof document === "undefined") return;
  for (const candidateId of [renderId, `d${renderId}`]) {
    const orphan = document.getElementById(candidateId);
    if (orphan) {
      orphan.remove();
    }
  }
}

export function enqueueMermaidRender<T>(fn: () => Promise<T>): Promise<T> {
  const next = mermaidQueue.then(fn, fn);
  mermaidQueue = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}
