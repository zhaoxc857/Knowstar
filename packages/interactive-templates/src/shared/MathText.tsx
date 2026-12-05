import React, { useMemo } from "react";
import katex from "katex";
import "katex/dist/katex.min.css";

interface Segment {
  kind: "text" | "inline" | "display";
  content: string;
}

const MATH_PATTERN = /(\$\$[\s\S]+?\$\$|\\\[[\s\S]+?\\\]|\\\([\s\S]+?\\\)|\$(?:\\.|[^$\n])+?\$)/g;

function splitMathSegments(text: string): Segment[] {
  const segments: Segment[] = [];
  let lastIndex = 0;

  for (const match of text.matchAll(MATH_PATTERN)) {
    const idx = match.index ?? 0;
    if (idx > lastIndex) {
      segments.push({ kind: "text", content: text.slice(lastIndex, idx) });
    }
    const token = match[0];
    if (token.startsWith("$$") && token.endsWith("$$")) {
      segments.push({ kind: "display", content: token.slice(2, -2).trim() });
    } else if (token.startsWith("\\[") && token.endsWith("\\]")) {
      segments.push({ kind: "display", content: token.slice(2, -2).trim() });
    } else if (token.startsWith("\\(") && token.endsWith("\\)")) {
      segments.push({ kind: "inline", content: token.slice(2, -2).trim() });
    } else if (token.startsWith("$") && token.endsWith("$")) {
      segments.push({ kind: "inline", content: token.slice(1, -1).trim() });
    } else {
      segments.push({ kind: "text", content: token });
    }
    lastIndex = idx + token.length;
  }

  if (lastIndex < text.length) {
    segments.push({ kind: "text", content: text.slice(lastIndex) });
  }

  return segments;
}

export interface MathTextProps {
  text: string;
  className?: string;
}

export const MathText: React.FC<MathTextProps> = ({ text, className }) => {
  const segments = useMemo(() => splitMathSegments(text ?? ""), [text]);

  return (
    <span className={className}>
      {segments.map((seg, idx) => {
        if (seg.kind === "text") {
          return <React.Fragment key={idx}>{seg.content}</React.Fragment>;
        }
        const html = katex.renderToString(seg.content, {
          displayMode: seg.kind === "display",
          throwOnError: false,
          strict: false,
          trust: false,
          output: "htmlAndMathml",
        });
        return seg.kind === "display" ? (
          <span
            key={idx}
            className="ks-math-display"
            dangerouslySetInnerHTML={{ __html: html }}
          />
        ) : (
          <span
            key={idx}
            className="ks-math-inline"
            dangerouslySetInnerHTML={{ __html: html }}
          />
        );
      })}
    </span>
  );
};
