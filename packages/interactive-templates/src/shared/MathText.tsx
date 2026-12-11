import React, { useMemo } from "react";
import katex from "katex";
import "katex/dist/katex.min.css";

export interface Segment {
  kind: "text" | "inline" | "display";
  content: string;
}

interface RenderedSegment extends Segment {
  html?: string;
}

function isAsciiDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

function findUnescapedDelimiter(text: string, delimiter: string, from: number): number {
  let i = from;
  while (i <= text.length - delimiter.length) {
    if (text[i] === "\\") {
      i += 2;
      continue;
    }
    if (text.startsWith(delimiter, i)) {
      return i;
    }
    i += 1;
  }
  return -1;
}

export function splitMathSegments(text: string): Segment[] {
  const segments: Segment[] = [];
  let textBuf = "";
  const flushText = () => {
    if (textBuf.length > 0) {
      segments.push({ kind: "text", content: textBuf });
      textBuf = "";
    }
  };

  let i = 0;
  while (i < text.length) {
    if (text[i] === "\\" && text[i + 1] === "$") {
      textBuf += "$";
      i += 2;
      continue;
    }

    if (text.startsWith("$$", i)) {
      const closeIdx = findUnescapedDelimiter(text, "$$", i + 2);
      if (closeIdx > i + 2) {
        const inner = text.slice(i + 2, closeIdx).trim();
        if (inner.length > 0) {
          flushText();
          segments.push({ kind: "display", content: inner });
          i = closeIdx + 2;
          continue;
        }
      }
    }

    if (text.startsWith("\\[", i)) {
      const closeIdx = text.indexOf("\\]", i + 2);
      if (closeIdx > i + 2) {
        const inner = text.slice(i + 2, closeIdx).trim();
        if (inner.length > 0) {
          flushText();
          segments.push({ kind: "display", content: inner });
          i = closeIdx + 2;
          continue;
        }
      }
    }

    if (text.startsWith("\\(", i)) {
      const closeIdx = text.indexOf("\\)", i + 2);
      if (closeIdx > i + 2) {
        const inner = text.slice(i + 2, closeIdx).trim();
        if (inner.length > 0) {
          flushText();
          segments.push({ kind: "inline", content: inner });
          i = closeIdx + 2;
          continue;
        }
      }
    }

    if (text[i] === "$") {
      const prevChar = i > 0 ? text[i - 1] : "";
      const nextChar = i + 1 < text.length ? text[i + 1] : "";
      const canOpen =
        prevChar !== "$" &&
        !isAsciiDigit(prevChar) &&
        nextChar.length > 0 &&
        nextChar !== "$" &&
        !/\s/.test(nextChar);

      if (canOpen) {
        let matchedClose = -1;
        let j = i + 1;
        while (j < text.length) {
          const ch = text[j];
          if (ch === "\n" || ch === "\r") {
            break;
          }
          if (ch === "\\" && j + 1 < text.length && text[j + 1] !== "\n" && text[j + 1] !== "\r") {
            j += 2;
            continue;
          }
          if (ch === "$") {
            const beforeClose = text[j - 1];
            const afterClose = j + 1 < text.length ? text[j + 1] : "";
            if (
              !/\s/.test(beforeClose) &&
              afterClose !== "$" &&
              !isAsciiDigit(afterClose)
            ) {
              matchedClose = j;
            }
            break;
          }
          j += 1;
        }

        if (matchedClose > i + 1) {
          flushText();
          segments.push({ kind: "inline", content: text.slice(i + 1, matchedClose).trim() });
          i = matchedClose + 1;
          continue;
        }
      }
    }

    textBuf += text[i];
    i += 1;
  }

  flushText();
  return segments;
}

export interface MathTextProps {
  text: string;
  className?: string;
}

export const MathText: React.FC<MathTextProps> = React.memo(({ text, className }) => {
  const renderedSegments = useMemo<RenderedSegment[]>(() => {
    const rawSegments = splitMathSegments(text ?? "");
    return rawSegments.map((seg) => {
      if (seg.kind === "text") {
        return seg;
      }
      const html = katex.renderToString(seg.content, {
        displayMode: seg.kind === "display",
        throwOnError: false,
        strict: false,
        trust: false,
        output: "htmlAndMathml",
      });
      return { ...seg, html };
    });
  }, [text]);

  return (
    <span className={className}>
      {renderedSegments.map((seg, idx) => {
        if (seg.kind === "text") {
          return <React.Fragment key={idx}>{seg.content}</React.Fragment>;
        }
        return seg.kind === "display" ? (
          <span
            key={idx}
            className="ks-math-display"
            dangerouslySetInnerHTML={{ __html: seg.html ?? "" }}
          />
        ) : (
          <span
            key={idx}
            className="ks-math-inline"
            dangerouslySetInnerHTML={{ __html: seg.html ?? "" }}
          />
        );
      })}
    </span>
  );
});

MathText.displayName = "MathText";
