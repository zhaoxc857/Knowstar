import React from "react";
import { createRoot } from "react-dom/client";
import { ConceptMapApp } from "./ConceptMapApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <ConceptMapApp />
    </React.StrictMode>,
  );
}
