export const SLIM_MERMAID_SCRIPT_SRC = "/sandbox-libs/mermaid.js";
const SLIM_MERMAID_ATTR = "data-ks-mermaid-slim";

export interface SlimMermaidRenderResult {
  svg: string;
  diagramType?: string;
  bindFunctions?: (element: Element) => void;
}

export interface SlimMermaidParseResult {
  diagramType: string;
  config: Record<string, unknown>;
}

export interface SlimMermaidParseOptions {
  suppressErrors?: boolean;
}

export interface SlimMermaidRunOptions {
  querySelector?: string;
  nodes?: ArrayLike<HTMLElement>;
  postRenderCallback?: (id: string) => unknown;
  suppressErrors?: boolean;
}

export type SlimMermaidParseErrorHandler = (err: unknown, hash?: unknown) => void;

export interface SlimMermaidRuntime {
  startOnLoad?: boolean;
  parseError?: SlimMermaidParseErrorHandler;
  initialize: (config?: Record<string, unknown>) => void;
  render: (
    id: string,
    text: string,
    svgContainingElement?: Element,
  ) => Promise<SlimMermaidRenderResult>;
  parse: (
    text: string,
    parseOptions?: SlimMermaidParseOptions,
  ) => Promise<SlimMermaidParseResult | boolean>;
  run: (options?: SlimMermaidRunOptions) => Promise<void>;
  init?: (
    config?: Record<string, unknown>,
    nodes?: string | HTMLElement | NodeListOf<HTMLElement>,
    callback?: (id: string) => unknown,
  ) => Promise<void>;
  detectType?: (text: string, config?: Record<string, unknown>) => string;
  setParseErrorHandler?: (handler: SlimMermaidParseErrorHandler) => void;
  registerExternalDiagrams?: (
    diagrams: unknown[],
    opts?: { lazyLoad?: boolean },
  ) => Promise<void>;
  registerLayoutLoaders?: (loaders: unknown[]) => void;
  registerIconPacks?: (packs: unknown[]) => void;
}

interface GlobalWithMermaid {
  mermaid?: SlimMermaidRuntime;
}

let inflightLoad: Promise<{ default: SlimMermaidRuntime }> | null = null;
let queuedConfig: { hasValue: boolean; config: Record<string, unknown> | undefined } = {
  hasValue: false,
  config: undefined,
};
let queuedParseErrorHandler:
  | { hasValue: boolean; handler: SlimMermaidParseErrorHandler }
  | null = null;

function getGlobalMermaid(): SlimMermaidRuntime | null {
  const candidate = (globalThis as unknown as GlobalWithMermaid).mermaid;
  if (
    candidate &&
    typeof candidate.initialize === "function" &&
    typeof candidate.render === "function"
  ) {
    return candidate;
  }
  return null;
}

function flushQueuedState(runtime: SlimMermaidRuntime): void {
  if (queuedParseErrorHandler?.hasValue) {
    const handler = queuedParseErrorHandler.handler;
    queuedParseErrorHandler = null;
    if (typeof runtime.setParseErrorHandler === "function") {
      runtime.setParseErrorHandler(handler);
    } else {
      runtime.parseError = handler;
    }
  }
  if (queuedConfig.hasValue) {
    const cfg = queuedConfig.config;
    queuedConfig = { hasValue: false, config: undefined };
    runtime.initialize(cfg);
  }
}

/**
 * Injects `<script src="/sandbox-libs/mermaid.js">` at most once and resolves `{ default: window.mermaid }`.
 * On load or evaluation failure, cleans up the failed `<script>` node and resets internal state
 * so subsequent render attempts retry cleanly without poisoning ES module state.
 */
export function loadSlimMermaid(): Promise<{ default: SlimMermaidRuntime }> {
  const existingRuntime = getGlobalMermaid();
  if (existingRuntime) {
    return Promise.resolve({ default: existingRuntime });
  }
  if (inflightLoad) {
    return inflightLoad;
  }
  if (typeof document === "undefined") {
    return Promise.reject(
      new Error("Cannot load slim Mermaid runtime when document is undefined."),
    );
  }

  inflightLoad = new Promise<{ default: SlimMermaidRuntime }>((resolve, reject) => {
    let script = document.querySelector<HTMLScriptElement>(
      `script[${SLIM_MERMAID_ATTR}="true"]`,
    );
    const createdNew = !script;
    if (!script) {
      script = document.createElement("script");
      script.src = SLIM_MERMAID_SCRIPT_SRC;
      script.async = true;
      script.setAttribute(SLIM_MERMAID_ATTR, "true");
    }

    const cleanupListeners = () => {
      script?.removeEventListener("load", handleLoad);
      script?.removeEventListener("error", handleError);
    };

    const fail = (err: Error) => {
      cleanupListeners();
      script?.remove();
      inflightLoad = null;
      reject(err);
    };

    function handleLoad() {
      cleanupListeners();
      const loaded = getGlobalMermaid();
      if (!loaded) {
        fail(
          new Error(
            "Slim Mermaid script loaded without exposing globalThis.mermaid.",
          ),
        );
        return;
      }
      script?.setAttribute("data-ks-loaded", "true");
      inflightLoad = null;
      resolve({ default: loaded });
    }

    function handleError() {
      fail(new Error(`Failed to load slim Mermaid runtime from ${SLIM_MERMAID_SCRIPT_SRC}`));
    }

    script.addEventListener("load", handleLoad);
    script.addEventListener("error", handleError);

    if (createdNew) {
      const mountTarget = document.head ?? document.documentElement ?? document.body;
      if (!mountTarget) {
        fail(new Error("Cannot mount slim Mermaid script: document has no head or body."));
        return;
      }
      mountTarget.appendChild(script);
    } else if (script.getAttribute("data-ks-loaded") === "true") {
      handleLoad();
    }
  });

  return inflightLoad;
}

const slimMermaid: SlimMermaidRuntime = {
  initialize(config?: Record<string, unknown>): void {
    const runtime = getGlobalMermaid();
    if (runtime) {
      queuedConfig = { hasValue: false, config: undefined };
      runtime.initialize(config);
      return;
    }
    queuedConfig = { hasValue: true, config };
  },

  async render(
    id: string,
    text: string,
    svgContainingElement?: Element,
  ): Promise<SlimMermaidRenderResult> {
    const { default: runtime } = await loadSlimMermaid();
    flushQueuedState(runtime);
    return runtime.render(id, text, svgContainingElement);
  },

  async parse(
    text: string,
    parseOptions?: SlimMermaidParseOptions,
  ): Promise<SlimMermaidParseResult | boolean> {
    const { default: runtime } = await loadSlimMermaid();
    flushQueuedState(runtime);
    return runtime.parse(text, parseOptions);
  },

  async run(options?: SlimMermaidRunOptions): Promise<void> {
    const { default: runtime } = await loadSlimMermaid();
    flushQueuedState(runtime);
    return runtime.run(options);
  },

  async init(
    config?: Record<string, unknown>,
    nodes?: string | HTMLElement | NodeListOf<HTMLElement>,
    callback?: (id: string) => unknown,
  ): Promise<void> {
    const { default: runtime } = await loadSlimMermaid();
    flushQueuedState(runtime);
    if (typeof runtime.init === "function") {
      await runtime.init(config, nodes, callback);
    } else {
      if (config) runtime.initialize(config);
      await runtime.run({ postRenderCallback: callback });
    }
  },

  setParseErrorHandler(handler: SlimMermaidParseErrorHandler): void {
    const runtime = getGlobalMermaid();
    if (runtime) {
      if (typeof runtime.setParseErrorHandler === "function") {
        runtime.setParseErrorHandler(handler);
      } else {
        runtime.parseError = handler;
      }
      return;
    }
    queuedParseErrorHandler = { hasValue: true, handler };
  },
};

export function resetSlimMermaidLoaderForTests(): void {
  inflightLoad = null;
  queuedConfig = { hasValue: false, config: undefined };
  queuedParseErrorHandler = null;
  if (typeof document !== "undefined") {
    document
      .querySelectorAll(`script[${SLIM_MERMAID_ATTR}="true"]`)
      .forEach((node) => node.remove());
  }
}

export default slimMermaid;
