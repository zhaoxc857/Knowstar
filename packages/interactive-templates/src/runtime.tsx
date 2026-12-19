import React from "react";
import { createRoot } from "react-dom/client";
import { InteractiveRuntimeRoot, resolveTemplateSlugFromDocument } from "./InteractiveRuntimeRoot";

function mountInteractiveRuntime(): void {
  const rootEl = document.getElementById("root");
  if (!rootEl) {
    return;
  }
  const slug = resolveTemplateSlugFromDocument(document);
  createRoot(rootEl).render(
    <React.StrictMode>
      <InteractiveRuntimeRoot slug={slug} />
    </React.StrictMode>,
  );
}

if (typeof document !== "undefined") {
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountInteractiveRuntime, { once: true });
  } else {
    mountInteractiveRuntime();
  }
}
