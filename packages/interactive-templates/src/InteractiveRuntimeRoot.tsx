import React from "react";
import { ComparisonTableApp } from "./templates/comparison-table/ComparisonTableApp";
import { ConceptMapApp } from "./templates/concept-map/ConceptMapApp";
import { FlashcardsApp } from "./templates/flashcards/FlashcardsApp";
import { MindmapApp } from "./templates/mindmap/MindmapApp";
import { ParamExplorerApp } from "./templates/param-explorer/ParamExplorerApp";
import { QuizApp } from "./templates/quiz/QuizApp";
import { StepDerivationApp } from "./templates/step-derivation/StepDerivationApp";
import { TimelineApp } from "./templates/timeline/TimelineApp";
import type { TemplateSlug } from "./index";

const TEMPLATE_COMPONENTS: Record<TemplateSlug, React.ComponentType> = {
  flashcards: FlashcardsApp,
  quiz: QuizApp,
  "concept-map": ConceptMapApp,
  timeline: TimelineApp,
  "step-derivation": StepDerivationApp,
  "param-explorer": ParamExplorerApp,
  "comparison-table": ComparisonTableApp,
  mindmap: MindmapApp,
};

function isTemplateSlug(value: string | null | undefined): value is TemplateSlug {
  return Boolean(value && Object.prototype.hasOwnProperty.call(TEMPLATE_COMPONENTS, value));
}

export function resolveTemplateSlugFromDocument(doc: Document = document): TemplateSlug {
  const candidates = [
    doc.getElementById("root")?.getAttribute("data-ks-template"),
    doc.documentElement?.getAttribute("data-ks-template"),
    doc.querySelector('meta[name="ks-template"]')?.getAttribute("content"),
  ];
  for (const raw of candidates) {
    const trimmed = raw?.trim();
    if (isTemplateSlug(trimmed)) {
      return trimmed;
    }
  }
  return "flashcards";
}

export interface InteractiveRuntimeRootProps {
  slug?: string;
}

export const InteractiveRuntimeRoot: React.FC<InteractiveRuntimeRootProps> = ({ slug }) => {
  const resolved: TemplateSlug = isTemplateSlug(slug?.trim())
    ? (slug!.trim() as TemplateSlug)
    : resolveTemplateSlugFromDocument();
  const TemplateComponent = TEMPLATE_COMPONENTS[resolved];
  return <TemplateComponent />;
};
