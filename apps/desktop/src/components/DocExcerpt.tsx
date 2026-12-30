import { memo, useDeferredValue } from "react";
import { useTranslation } from "react-i18next";
import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import "katex/dist/katex.min.css";
import { normalizeKnowStarMarkdown } from "./docPlugins";
import { mathOptions, mayContainMath, rehypeStudyMath, slideBookmark } from "./studyMath";

// Selection previews are text and formulas only. Never fetch attachments,
// run a diagram or create links and cards inside an existing button.
export const DocExcerpt = memo(function DocExcerpt({ text: source }: { text: string }) {
  const text = slideBookmark(source);
  if (!mayContainMath(text)) return <span className="whitespace-pre-line">{text}</span>;
  return (
    <span className="ks-excerpt">
      <ReactMarkdown remarkPlugins={[remarkMath]}
        rehypePlugins={[rehypeStudyMath, [rehypeKatex, mathOptions]]}
        disallowedElements={["a", "img", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "ul", "ol", "li", "hr"]}
        components={{ p: ({ children }) => <span className="whitespace-pre-line">{children}</span> }}
        unwrapDisallowed skipHtml>
        {normalizeKnowStarMarkdown(text)}
      </ReactMarkdown>
    </span>
  );
});

// Keep the editable string verbatim. A long pasted formula shouldn't
// block typing, and a plain note doesn't need a second copy.
export function MathInputPreview({ text }: { text: string }) {
  const { t } = useTranslation();
  const preview = useDeferredValue(text);
  if (!mayContainMath(preview)) return null;
  return (
    <div role="group" aria-label={t("quickNotes.preview")}
      className="max-h-24 min-w-0 overflow-auto rounded-md border border-border bg-background px-2 py-1.5 text-sm [overflow-wrap:anywhere]">
      <DocExcerpt text={preview} />
    </div>
  );
}
