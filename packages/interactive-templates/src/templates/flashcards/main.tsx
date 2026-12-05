import React from "react";
import { createRoot } from "react-dom/client";
import { FlashcardsApp } from "./FlashcardsApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <FlashcardsApp />
    </React.StrictMode>,
  );
}
