import katex from "katex";
import { mathOptions } from "./studyMath";

// These empty hosts are owned by KaTeX. Keep headings and checklist labels
// synchronous for StudyDocument, prioritize scroll destinations, and fill the
// rest in short batches without blocking typing or navigation.
export function typesetLongDocument(root: HTMLElement) {
  const hosts = Array.from(root.querySelectorAll<HTMLElement>("[data-ks-formula]:empty"));
  if (!hosts.length) return;
  // Short labels and constants recur across tables. Cache only within this
  // document and clone the complete visual and MathML trees together.
  const samples = new Map<string, Element>();
  let stopped = false;
  let cursor = 0;
  let frame = 0;
  // One target per source page lets the browser skip layout of the thousands
  // of offscreen table cells and symbols. Other documents still use single hosts.
  const groups = new Map<HTMLElement, HTMLElement[]>();
  const observer = new IntersectionObserver(entries => {
    if (stopped) return;
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      const target = entry.target as HTMLElement;
      const page = groups.get(target);
      if (page) {
        page.forEach(render);
        observer.unobserve(target);
        groups.delete(target);
      } else if (target.hasAttribute("data-ks-formula")) {
        render(target);
      }
    }
  }, { rootMargin: "1600px 0px" });

  function render(host: HTMLElement) {
    if (host.firstChild) return;
    observer.unobserve(host);
    const tex = host.dataset.ksFormula ?? "";
    const displayMode = host.hasAttribute("data-display");
    const key = !displayMode && tex.length <= 96 ? tex : undefined;
    const existing = key && samples.get(key);
    if (existing) {
      host.appendChild(existing.cloneNode(true));
      return;
    }
    try {
      katex.render(tex, host, { ...mathOptions, displayMode });
      if (key && samples.size < 768 && host.childNodes.length === 1 &&
        host.firstElementChild?.classList.contains("katex")) {
        samples.set(key, host.firstElementChild);
      }
    } catch {
      const error = document.createElement("span");
      error.className = "katex-error";
      error.textContent = tex;
      host.replaceChildren(error);
    }
  }

  for (const [i, host] of hosts.entries()) {
    if (i < 96 || host.closest("h1, h2, h3, .task-list-item")) {
      render(host);
      continue;
    }
    const page = host.closest<HTMLElement>("[data-study-page]");
    if (!page) observer.observe(host);
    else {
      const previous = groups.get(page);
      if (previous) previous.push(host);
      else groups.set(page, [host]);
    }
  }
  for (const page of groups.keys()) observer.observe(page);

  function advance(print: boolean) {
    if (stopped) return;
    const end = performance.now() + 6;
    while (cursor < hosts.length) {
      render(hosts[cursor++]);
      if (!print && performance.now() >= end) break;
    }
    if (cursor < hosts.length) frame = requestAnimationFrame(() => advance(false));
    else stop();
  }
  function printAll() { advance(true); }
  function stop() {
    stopped = true;
    groups.clear();
    samples.clear();
    window.removeEventListener("keydown", fullText);
    clearTimeout(start);
    cancelAnimationFrame(frame);
    observer.disconnect();
    window.removeEventListener("beforeprint", printAll);
  }
  // Very large reviews stay responsive while reading at either end. Printing,
  // selection across the entire course and find still need the complete text.
  function fullText(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && /^(a|f)$/i.test(event.key) &&
        !(event.target instanceof HTMLElement && event.target.closest("input,textarea,[contenteditable=true]"))) {
      printAll();
    }
  }
  const paged = root.querySelectorAll("[data-study-page]").length >= 80;
  window.addEventListener("beforeprint", printAll);
  if (paged) window.addEventListener("keydown", fullText);
  // Without page boundaries, progressively finish all typesetting after paint.
  const start = paged ? undefined : window.setTimeout(() => {
    if (!stopped) frame = requestAnimationFrame(() => advance(false));
  }, 800);
  return stop;
}
