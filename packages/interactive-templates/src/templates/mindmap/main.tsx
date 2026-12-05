import React from "react";
import { createRoot } from "react-dom/client";
import { MindmapApp } from "./MindmapApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <MindmapApp />
    </React.StrictMode>,
  );
}
