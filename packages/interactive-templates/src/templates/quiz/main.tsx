import React from "react";
import { createRoot } from "react-dom/client";
import { QuizApp } from "./QuizApp";

const rootEl = document.getElementById("root");
if (rootEl) {
  createRoot(rootEl).render(
    <React.StrictMode>
      <QuizApp />
    </React.StrictMode>,
  );
}
