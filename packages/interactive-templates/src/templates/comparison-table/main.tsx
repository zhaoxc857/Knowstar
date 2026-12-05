import React from "react";
import { createRoot } from "react-dom/client";
import { ComparisonTableApp } from "./ComparisonTableApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <ComparisonTableApp />
    </React.StrictMode>,
  );
}
