import React from "react";
import { createRoot } from "react-dom/client";
import { TimelineApp } from "./TimelineApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <TimelineApp />
    </React.StrictMode>,
  );
}
