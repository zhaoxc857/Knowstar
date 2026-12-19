import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import slimMermaid, {
  SLIM_MERMAID_SCRIPT_SRC,
  loadSlimMermaid,
  resetSlimMermaidLoaderForTests,
  type SlimMermaidRuntime,
} from "./mermaidSlimLoader";

interface GlobalMermaidHolder {
  mermaid?: SlimMermaidRuntime;
}

function setWindowMermaid(runtime: SlimMermaidRuntime | undefined): void {
  const holder = globalThis as unknown as GlobalMermaidHolder;
  if (runtime === undefined) {
    delete holder.mermaid;
  } else {
    holder.mermaid = runtime;
  }
}

function createFakeMermaidRuntime() {
  const initialize = vi.fn();
  const render = vi.fn(async (id: string, text: string) => ({
    svg: `<svg id="${id}"><text>${text}</text></svg>`,
    diagramType: "flowchart-v2",
  }));
  const parse = vi.fn(async () => ({ diagramType: "flowchart-v2", config: {} }));
  const run = vi.fn(async () => undefined);
  const setParseErrorHandler = vi.fn();
  const runtime: SlimMermaidRuntime = {
    initialize,
    render,
    parse,
    run,
    setParseErrorHandler,
  };
  return { runtime, initialize, render, parse, run, setParseErrorHandler };
}

describe("mermaidSlimLoader", () => {
  beforeEach(() => {
    setWindowMermaid(undefined);
    resetSlimMermaidLoaderForTests();
  });

  afterEach(() => {
    setWindowMermaid(undefined);
    resetSlimMermaidLoaderForTests();
  });

  it("reuses pre-loaded window.mermaid without injecting a duplicate <script> tag", async () => {
    const { runtime, initialize, render } = createFakeMermaidRuntime();
    setWindowMermaid(runtime);

    slimMermaid.initialize({ theme: "dark", startOnLoad: false });
    const out = await slimMermaid.render("mmd_1", "flowchart TD\n  A --> B");

    expect(document.querySelectorAll('script[data-ks-mermaid-slim="true"]')).toHaveLength(0);
    expect(initialize).toHaveBeenCalledTimes(1);
    expect(initialize).toHaveBeenCalledWith({ theme: "dark", startOnLoad: false });
    expect(render).toHaveBeenCalledWith("mmd_1", "flowchart TD\n  A --> B", undefined);
    expect(out.svg).toContain('<svg id="mmd_1">');
  });

  it("deduplicates concurrent loads into a single <script> tag and flushes queued initialize config", async () => {
    const { runtime, initialize, render, setParseErrorHandler } = createFakeMermaidRuntime();
    const errHandler = vi.fn();

    slimMermaid.setParseErrorHandler?.(errHandler);
    slimMermaid.initialize({ theme: "default", securityLevel: "strict" });

    const p1 = slimMermaid.render("mmd_a", "graph LR\n  X --> Y");
    const p2 = loadSlimMermaid();

    const scripts = document.querySelectorAll<HTMLScriptElement>(
      'script[data-ks-mermaid-slim="true"]',
    );
    expect(scripts).toHaveLength(1);
    expect(scripts[0].getAttribute("src")).toBe(SLIM_MERMAID_SCRIPT_SRC);

    setWindowMermaid(runtime);
    scripts[0].dispatchEvent(new Event("load"));

    const [res1, mod2] = await Promise.all([p1, p2]);
    expect(mod2.default).toBe(runtime);
    expect(setParseErrorHandler).toHaveBeenCalledWith(errHandler);
    expect(initialize).toHaveBeenCalledTimes(1);
    expect(initialize).toHaveBeenCalledWith({ theme: "default", securityLevel: "strict" });
    expect(render).toHaveBeenCalledTimes(1);
    expect(res1.svg).toContain("X --> Y");
  });

  it("cleans up failed <script> element on network error and succeeds on subsequent retry", async () => {
    const firstAttempt = slimMermaid.render("mmd_retry", "pie\n  \"A\" : 10");
    const failedScript = document.querySelector<HTMLScriptElement>(
      'script[data-ks-mermaid-slim="true"]',
    );
    expect(failedScript).not.toBeNull();

    failedScript!.dispatchEvent(new Event("error"));
    await expect(firstAttempt).rejects.toThrow(/Failed to load slim Mermaid runtime/);
    expect(document.querySelectorAll('script[data-ks-mermaid-slim="true"]')).toHaveLength(0);

    // Retry must inject a fresh <script> and succeed once window.mermaid is populated
    const { runtime, initialize, render } = createFakeMermaidRuntime();
    slimMermaid.initialize({ theme: "base", htmlLabels: false });
    const secondAttempt = slimMermaid.render("mmd_retry_2", "pie\n  \"A\" : 10");

    const retryScript = document.querySelector<HTMLScriptElement>(
      'script[data-ks-mermaid-slim="true"]',
    );
    expect(retryScript).not.toBeNull();
    setWindowMermaid(runtime);
    retryScript!.dispatchEvent(new Event("load"));

    const rendered = await secondAttempt;
    expect(initialize).toHaveBeenCalledWith({ theme: "base", htmlLabels: false });
    expect(render).toHaveBeenCalledTimes(1);
    expect(rendered.svg).toContain("mmd_retry_2");
  });

  it("rejects and recovers cleanly if <script> load event fires without exposing window.mermaid", async () => {
    const badLoad = loadSlimMermaid();
    const badScript = document.querySelector<HTMLScriptElement>(
      'script[data-ks-mermaid-slim="true"]',
    );
    expect(badScript).not.toBeNull();

    badScript!.dispatchEvent(new Event("load"));
    await expect(badLoad).rejects.toThrow(/without exposing globalThis\.mermaid/);
    expect(document.querySelectorAll('script[data-ks-mermaid-slim="true"]')).toHaveLength(0);

    const { runtime } = createFakeMermaidRuntime();
    const retryLoad = loadSlimMermaid();
    const goodScript = document.querySelector<HTMLScriptElement>(
      'script[data-ks-mermaid-slim="true"]',
    );
    setWindowMermaid(runtime);
    goodScript!.dispatchEvent(new Event("load"));

    const loaded = await retryLoad;
    expect(loaded.default).toBe(runtime);
  });
});
