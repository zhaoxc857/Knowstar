import { lazy, Suspense } from "react";
import { mayContainMath } from "./mathHint";

const DocExcerpt = lazy(() => import("./DocExcerpt").then(({ DocExcerpt }) => ({ default: DocExcerpt })));

// A label may be part of a button or a checkbox. Keep it inert and avoid
// loading Markdown, KaTeX and their styles on a plain dashboard.
export function StudyLabel({ text }: { text: string }) {
  if (!mayContainMath(text) && !text.includes("加粗斜体")) return <>{text}</>;
  return <Suspense fallback={text}><DocExcerpt text={text} /></Suspense>;
}
