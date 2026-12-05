import React from "react";
import { createRoot } from "react-dom/client";
import { StepDerivationApp } from "./StepDerivationApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <StepDerivationApp />
    </React.StrictMode>,
  );
}
