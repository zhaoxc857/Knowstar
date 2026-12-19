export const TEMPLATE_SLUGS = [
  "flashcards",
  "quiz",
  "concept-map",
  "timeline",
  "step-derivation",
  "param-explorer",
  "comparison-table",
  "mindmap",
] as const;

export type TemplateSlug = (typeof TEMPLATE_SLUGS)[number];

export { FlashcardsApp } from "./templates/flashcards/FlashcardsApp";
export { FLASHCARDS_SAMPLE, type FlashcardsData, type FlashcardItem } from "./templates/flashcards/sampleData";

export { QuizApp } from "./templates/quiz/QuizApp";
export { QUIZ_SAMPLE, type QuizData, type QuizQuestion, type QuizQuestionType } from "./templates/quiz/sampleData";

export { ConceptMapApp } from "./templates/concept-map/ConceptMapApp";
export { CONCEPT_MAP_SAMPLE, type ConceptMapData, type ConceptNode, type ConceptEdge } from "./templates/concept-map/sampleData";

export { TimelineApp } from "./templates/timeline/TimelineApp";
export { TIMELINE_SAMPLE, type TimelineData, type TimelineEvent, type TimelineStage } from "./templates/timeline/sampleData";

export { StepDerivationApp } from "./templates/step-derivation/StepDerivationApp";
export { STEP_DERIVATION_SAMPLE, type StepDerivationData, type DerivationStep } from "./templates/step-derivation/sampleData";

export { ParamExplorerApp } from "./templates/param-explorer/ParamExplorerApp";
export { PARAM_EXPLORER_SAMPLE, type ParamExplorerData, type ParamDefinition, type SeriesDefinition, type ParamPreset } from "./templates/param-explorer/sampleData";

export { ComparisonTableApp } from "./templates/comparison-table/ComparisonTableApp";
export { COMPARISON_TABLE_SAMPLE, type ComparisonTableData, type ComparisonItem, type ComparisonDimension } from "./templates/comparison-table/sampleData";

export { MindmapApp } from "./templates/mindmap/MindmapApp";
export { MINDMAP_SAMPLE, type MindmapData, type MindmapNode } from "./templates/mindmap/sampleData";

export { compileExpression, evaluateAst, evaluateExpression } from "./shared/safeExpr";
export { readKsData } from "./shared/ksData";
export { useKnowStarTheme, resolveInitialTheme, applyThemeToDocument } from "./shared/theme";
export { getTemplateUi, resolveTemplateLang, type TemplateLang } from "./shared/i18n";
export { MathText, splitMathSegments } from "./shared/MathText";
export { InteractiveRuntimeRoot, resolveTemplateSlugFromDocument } from "./InteractiveRuntimeRoot";
