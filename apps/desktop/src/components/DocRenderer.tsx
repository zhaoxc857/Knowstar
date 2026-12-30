import {
  Children,
  createContext,
  isValidElement,
  memo,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type ComponentPropsWithoutRef,
  type ReactElement,
  type ReactNode,
} from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  HelpCircle,
  Info,
  Lightbulb,
  MessageSquareWarning,
  OctagonAlert,
} from "lucide-react";
import ReactMarkdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import { mathOptions, rehypeStudyMath } from "./studyMath";
import { typesetLongDocument } from "./longStudyMath";
import "katex/dist/katex.min.css";
import { ReviewSourceBlock } from "./review/ReviewSourceBlock";
import { GuideDocument, GuideQuestion } from "./review/GuideQuestion";
import type { ReviewContext } from "./review/reviewMeta";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/form";
import { isSafeWebUrl, openExternalWebUrl } from "@/lib/external";
import { api, type ResolvedChunk } from "@/lib/ipc";
import { useDocumentDark } from "@/lib/useDocumentDark";
import {
  cleanupMermaidTempNodes,
  clearMermaidSandboxContainer,
  enqueueMermaidRender,
  getMermaidSandboxContainer,
  nextMermaidRenderId,
} from "@/lib/mermaidRuntime";
import { cn } from "@/lib/utils";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { CitationLink } from "./CitationLink";
import { FlashcardQuickModal } from "./FlashcardQuickModal";
import { SelectionActionMenu, type SelectionActionType } from "./SelectionActionMenu";
import {
  normalizeKnowStarMarkdown,
  remarkGitHubCallouts,
  remarkKnowStarCitations,
  remarkQuestionDirectives,
  remarkReviewSources,
  type CalloutKind,
} from "./docPlugins";

const MAX_DOC_RENDER_DEPTH = 2;
const CHUNKS_RESOLVE_DEBOUNCE_MS = 120;

const DocRenderDepthContext = createContext<number>(0);

export function isAllowedDocImageSrc(rawSrc: string | null | undefined): boolean {
  if (!rawSrc) return false;
  const trimmed = rawSrc.trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  if (lower.startsWith("data:image/")) return true;
  if (lower.startsWith("blob:")) return true;
  if (lower.startsWith("ks-media:")) return true;
  if (lower.startsWith("asset:")) return true;
  if (
    lower === "http://asset.localhost" ||
    lower.startsWith("http://asset.localhost/") ||
    lower === "https://asset.localhost" ||
    lower.startsWith("https://asset.localhost/") ||
    lower === "http://ks-media.localhost" ||
    lower.startsWith("http://ks-media.localhost/") ||
    lower === "https://ks-media.localhost" ||
    lower.startsWith("https://ks-media.localhost/") ||
    lower.startsWith("tauri://localhost/") ||
    lower.startsWith("http://tauri.localhost/") ||
    lower.startsWith("https://tauri.localhost/")
  ) {
    return true;
  }
  if (
    (trimmed.startsWith("/") && !trimmed.startsWith("//")) ||
    trimmed.startsWith("./") ||
    trimmed.startsWith("../")
  ) {
    return true;
  }
  return false;
}

export interface DocSelectionContext {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  artifactId?: string | null;
  page?: number | null;
  label?: string | null;
}

export interface DocRendererProps {
  review?: ReviewContext;
  reviewPractice?: ReactNode;
  content: string;
  citations?: Record<string, ResolvedChunk>;
  autoResolveCitations?: boolean;
  inline?: boolean;
  theme?: "light" | "dark";
  className?: string;
  onNavigateCitation?: (resolved: ResolvedChunk) => void;
  enableSelectionMenu?: boolean;
  interactiveTasks?: boolean;
  selectionContext?: DocSelectionContext;
  depth?: number;
}

function buildSelectionPrompt(
  action: Exclude<SelectionActionType, "addFlashcard">,
  selectedText: string,
  lang: string,
): string {
  const isZh = lang.toLowerCase().startsWith("zh");
  switch (action) {
    case "explain":
      return isZh
        ? `请详细解释以下选中内容：\n\n"${selectedText}"`
        : `Please explain the following selection in detail:\n\n"${selectedText}"`;
    case "example":
      return isZh
        ? `请针对以下内容举 1-2 个具体例子帮助理解：\n\n"${selectedText}"`
        : `Please give 1-2 concrete examples for the following selection:\n\n"${selectedText}"`;
    case "quiz":
      return isZh
        ? `请基于以下内容出一道练习题（包含参考答案与解析）：\n\n"${selectedText}"`
        : `Please create a practice question (with answer and explanation) based on:\n\n"${selectedText}"`;
    case "followUp":
      return "";
  }
}

const REHYPE_PLUGINS: ComponentProps<typeof ReactMarkdown>["rehypePlugins"] = [
  rehypeStudyMath,
  [rehypeKatex, mathOptions],
];

export { DocExcerpt } from "./DocExcerpt";

function safeDocUrlTransform(url: string, key: string): string {
  const trimmed = (url ?? "").trim();
  if (!trimmed) return "";
  if (key === "src" && isAllowedDocImageSrc(trimmed)) {
    return trimmed;
  }
  if (trimmed.startsWith("#")) {
    return trimmed;
  }
  const colon = trimmed.indexOf(":");
  const question = trimmed.indexOf("?");
  const hash = trimmed.indexOf("#");
  const slash = trimmed.indexOf("/");
  if (
    colon < 0 ||
    (slash > -1 && colon > slash) ||
    (question > -1 && colon > question) ||
    (hash > -1 && colon > hash)
  ) {
    return trimmed;
  }
  const scheme = trimmed.slice(0, colon).toLowerCase();
  if (scheme === "http" || scheme === "https" || scheme === "mailto") {
    return trimmed;
  }
  return "";
}

const MemoizedMarkdown = memo(function MemoizedMarkdown({
  content,
  remarkPlugins,
  components,
}: {
  content: string;
  remarkPlugins: ComponentProps<typeof ReactMarkdown>["remarkPlugins"];
  components: Components;
}) {
  return (
    <ReactMarkdown
      urlTransform={safeDocUrlTransform}
      remarkPlugins={remarkPlugins}
      rehypePlugins={components === LONG_STUDY_COMPONENTS ? [rehypeStudyMath] : REHYPE_PLUGINS}
      components={components}
    >
      {content}
    </ReactMarkdown>
  );
});

function MermaidBlock({ code, isDark }: { code: string; isDark: boolean }) {
  const { t } = useTranslation();
  const tRef = useRef(t);
  tRef.current = t;
  const baseId = useId().replace(/[^a-zA-Z0-9_-]/g, "_");
  const [svg, setSvg] = useState<string | null>(null);
  const [isUpdating, setIsUpdating] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [showSource, setShowSource] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setErrorMsg(null);
    setIsUpdating(true);

    const renderDiagram = async () => {
      try {
        const result = await enqueueMermaidRender(async () => {
          const mod = await import("mermaid");
          if (cancelled) return null;
          const mermaid = mod.default;
          mermaid.initialize({
            startOnLoad: false,
            theme: isDark ? "dark" : "default",
            securityLevel: "strict",
            htmlLabels: true,
            flowchart: {
              htmlLabels: true,
              useMaxWidth: true,
            },
            class: {
              htmlLabels: true,
            },
          });
          const renderId = nextMermaidRenderId(`ks_mermaid_${baseId}`);
          const sandbox = getMermaidSandboxContainer();
          try {
            const rendered = await mermaid.render(renderId, code, sandbox);
            return rendered;
          } finally {
            clearMermaidSandboxContainer();
            cleanupMermaidTempNodes(renderId);
          }
        });
        if (!cancelled && result) {
          setSvg(result.svg);
          setErrorMsg(null);
          setIsUpdating(false);
        }
      } catch (err) {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : String(err);
          setErrorMsg(msg || tRef.current("doc.mermaid.error"));
          setSvg(null);
          setIsUpdating(false);
        }
      }
    };

    void renderDiagram();
    return () => {
      cancelled = true;
    };
  }, [baseId, code, isDark]);

  if (errorMsg) {
    return (
      <div
        data-testid="mermaid-error-fallback"
        className="my-3 rounded-lg border border-destructive/40 bg-destructive/5 p-3 text-xs"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 font-medium text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span>{t("doc.mermaid.error")}</span>
          </div>
          <button
            type="button"
            onClick={() => setShowSource((v) => !v)}
            className="ks-glass-surface inline-flex items-center gap-1 rounded border px-2 py-0.5 text-[11px] text-foreground hover:bg-accent/65"
          >
            {showSource ? t("doc.mermaid.hideSource") : t("doc.mermaid.showSource")}
          </button>
        </div>
        {showSource && (
          <div className="mt-2">
            <div className="mb-1 text-[11px] font-medium text-muted-foreground">
              {t("doc.mermaid.sourceLabel")}
            </div>
            <pre className="m-0 overflow-x-auto rounded bg-muted p-2.5 text-xs">
              <code>{code}</code>
            </pre>
          </div>
        )}
      </div>
    );
  }

  if (!svg) {
    return (
      <div
        data-testid="mermaid-loading"
        className="my-3 rounded-lg border border-border bg-muted/40 p-4 text-xs text-muted-foreground"
      >
        {t("doc.mermaid.rendering")}
      </div>
    );
  }

  return (
    <div
      data-testid="mermaid-diagram"
      data-updating={isUpdating ? "true" : undefined}
      className={cn(
        "ks-glass-surface my-3 overflow-x-auto rounded-xl border p-3 transition-opacity duration-150 [&>svg]:mx-auto [&>svg]:block [&>svg]:h-auto [&>svg]:max-w-full",
        isUpdating && "opacity-75",
      )}
      dangerouslySetInnerHTML={{ __html: svg }}
    />
  );
}

interface ParsedQuestion {
  stem: string;
  options: string[];
  answer?: string;
  explanation?: string;
  type?: string;
  difficulty?: string | number;
}

function normalizeQuestionObj(obj: Record<string, unknown>): ParsedQuestion | null {
  const stemRaw = obj.stem ?? obj.question ?? obj.prompt;
  if (typeof stemRaw !== "string" || !stemRaw.trim()) return null;

  const rawOptions = obj.options ?? obj.choices;
  const options: string[] = Array.isArray(rawOptions)
    ? rawOptions
        .map((item) => {
          if (typeof item === "string") return item;
          if (item && typeof item === "object") {
            const label = "label" in item ? String(item.label ?? "") : "";
            const text = "text" in item ? String(item.text ?? "") : "";
            return label && text ? `${label}. ${text}` : text || label;
          }
          return "";
        })
        .filter(Boolean)
    : [];

  const answer =
    obj.answer !== undefined && obj.answer !== null ? String(obj.answer) : undefined;
  const explanation =
    typeof obj.explanation === "string" && obj.explanation.trim()
      ? obj.explanation
      : undefined;
  const type = typeof obj.type === "string" ? obj.type : undefined;
  const difficulty =
    typeof obj.difficulty === "string" || typeof obj.difficulty === "number"
      ? obj.difficulty
      : undefined;

  return {
    stem: stemRaw.trim(),
    options,
    answer,
    explanation,
    type,
    difficulty,
  };
}

function unquoteYamlScalar(rawVal: string): string {
  const trimmed = rawVal.trim();
  if (trimmed.startsWith('"')) {
    let out = "";
    let esc = false;
    for (let i = 1; i < trimmed.length; i += 1) {
      const ch = trimmed[i];
      if (esc) {
        if (ch === "n") out += "\n";
        else if (ch === "t") out += "\t";
        else if (ch === "r") out += "\r";
        else out += ch;
        esc = false;
        continue;
      }
      if (ch === "\\") {
        esc = true;
        continue;
      }
      if (ch === '"') {
        return out;
      }
      out += ch;
    }
    return trimmed.slice(1);
  }
  if (trimmed.startsWith("'")) {
    let out = "";
    for (let i = 1; i < trimmed.length; i += 1) {
      const ch = trimmed[i];
      if (ch === "'" && trimmed[i + 1] === "'") {
        out += "'";
        i += 1;
        continue;
      }
      if (ch === "'") {
        return out;
      }
      out += ch;
    }
    return trimmed.slice(1);
  }
  // Strip unquoted trailing comment ("value # comment")
  return trimmed.replace(/\s+#.*$/, "").trim();
}

function stripInlineYamlComment(rawVal: string): string {
  const trimmed = rawVal.trim();
  let inSingle = false;
  let inDouble = false;
  let esc = false;
  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (esc) {
      esc = false;
      continue;
    }
    if (inDouble) {
      if (ch === "\\") esc = true;
      else if (ch === '"') inDouble = false;
      continue;
    }
    if (inSingle) {
      if (ch === "'" && trimmed[i + 1] === "'") {
        i += 1;
      } else if (ch === "'") {
        inSingle = false;
      }
      continue;
    }
    if (ch === '"') inDouble = true;
    else if (ch === "'") inSingle = true;
    else if (ch === "#" && (i === 0 || /\s/.test(trimmed[i - 1]))) {
      return trimmed.slice(0, i).trim();
    }
  }
  return trimmed;
}

function parseInlineYamlArray(rawVal: string): string[] | null {
  const cleaned = stripInlineYamlComment(rawVal);
  if (!cleaned.startsWith("[") || !cleaned.endsWith("]")) {
    return null;
  }
  const inner = cleaned.slice(1, -1).trim();
  if (!inner) return [];

  const items: string[] = [];
  let cur = "";
  let inSingle = false;
  let inDouble = false;
  let esc = false;
  let depth = 0;

  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (esc) {
      cur += ch;
      esc = false;
      continue;
    }
    if (inDouble) {
      cur += ch;
      if (ch === "\\") esc = true;
      else if (ch === '"') inDouble = false;
      continue;
    }
    if (inSingle) {
      cur += ch;
      if (ch === "'" && inner[i + 1] === "'") {
        cur += inner[i + 1];
        i += 1;
      } else if (ch === "'") {
        inSingle = false;
      }
      continue;
    }
    if (ch === '"') {
      inDouble = true;
      cur += ch;
    } else if (ch === "'") {
      inSingle = true;
      cur += ch;
    } else if (ch === "[" || ch === "(" || ch === "{") {
      depth += 1;
      cur += ch;
    } else if (ch === "]" || ch === ")" || ch === "}") {
      depth = Math.max(0, depth - 1);
      cur += ch;
    } else if (ch === "," && depth === 0) {
      const token = cur.trim();
      if (token) items.push(unquoteYamlScalar(token));
      cur = "";
    } else {
      cur += ch;
    }
  }
  const tail = cur.trim();
  if (tail) items.push(unquoteYamlScalar(tail));
  return items;
}

function foldBlockLines(lines: string[]): string {
  const out: string[] = [];
  let paragraphBuf: string[] = [];
  const flushParagraph = () => {
    if (paragraphBuf.length > 0) {
      out.push(paragraphBuf.join(" "));
      paragraphBuf = [];
    }
  };
  for (const line of lines) {
    if (!line.trim()) {
      flushParagraph();
      out.push("");
    } else if (/^[ \t]/.test(line)) {
      flushParagraph();
      out.push(line);
    } else {
      paragraphBuf.push(line.trim());
    }
  }
  flushParagraph();
  return out.join("\n").replace(/\n{3,}/g, "\n\n");
}

function parseSimpleYamlQuestion(raw: string): ParsedQuestion | null {
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const record: Record<string, unknown> = {};
  let currentListKey: string | null = null;
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) {
      i += 1;
      continue;
    }

    const indent = line.length - line.trimStart().length;

    if (trimmed.startsWith("- ") && currentListKey) {
      const arr = (record[currentListKey] as string[] | undefined) ?? [];
      arr.push(unquoteYamlScalar(trimmed.slice(2)));
      record[currentListKey] = arr;
      i += 1;
      continue;
    }

    const colonIdx = trimmed.indexOf(":");
    if (colonIdx === -1) return null;
    const key = trimmed.slice(0, colonIdx).trim();
    const rawRest = trimmed.slice(colonIdx + 1).trim();
    if (!key) return null;

    const blockMatch = /^([|>])(\d+)?([+-])?(?:\s+#.*)?$/.exec(rawRest);
    if (blockMatch) {
      currentListKey = null;
      const style = blockMatch[1];
      const explicitIndent = blockMatch[2] ? Number(blockMatch[2]) : null;
      const chomp = blockMatch[3] ?? "";
      const collected: string[] = [];
      let j = i + 1;
      while (j < lines.length) {
        const nextLine = lines[j];
        if (!nextLine.trim()) {
          collected.push("");
          j += 1;
          continue;
        }
        const nextIndent = nextLine.length - nextLine.trimStart().length;
        if (nextIndent <= indent) {
          break;
        }
        collected.push(nextLine);
        j += 1;
      }

      while (collected.length > 0 && !collected[collected.length - 1].trim()) {
        if (chomp === "+") break;
        collected.pop();
      }

      const nonBlankIndents = collected
        .filter((l) => l.trim().length > 0)
        .map((l) => l.length - l.trimStart().length);
      const stripIndent =
        explicitIndent !== null
          ? indent + explicitIndent
          : nonBlankIndents.length > 0
            ? Math.min(...nonBlankIndents)
            : 0;
      const dedented = collected.map((l) => (l.trim() ? l.slice(Math.min(stripIndent, l.length)) : ""));
      record[key] = style === ">" ? foldBlockLines(dedented) : dedented.join("\n");
      i = j;
      continue;
    }

    const cleanedVal = stripInlineYamlComment(rawRest);
    if (!cleanedVal) {
      currentListKey = key;
      record[key] = [];
      i += 1;
      continue;
    }

    currentListKey = null;
    const inlineArr = parseInlineYamlArray(cleanedVal);
    if (inlineArr !== null) {
      record[key] = inlineArr;
    } else {
      record[key] = unquoteYamlScalar(rawRest);
    }
    i += 1;
  }

  return normalizeQuestionObj(record);
}

function parseQuestionBlock(raw: string): ParsedQuestion | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return normalizeQuestionObj(parsed as Record<string, unknown>);
    }
  } catch {
    // Fallback to simple YAML-like format
  }

  return parseSimpleYamlQuestion(trimmed);
}

function QuestionPreviewCard({
  raw,
  depth,
  guideNumber,
}: {
  raw: string;
  depth: number;
  guideNumber?: number;
}) {
  const { t } = useTranslation();
  const { review, askAboutQuestion, isDark } = useContext(DocRenderConfigContext);
  const theme = isDark ? "dark" : "light";
  const [showAnswer, setShowAnswer] = useState(false);
  const [attempt, setAttempt] = useState("");
  const panelId = useId();
  const noteId = useId();

  const parsed = useMemo(() => parseQuestionBlock(raw), [raw]);
  const nextDepth = depth + 1;
  const guidePayload = review && /"cardKey"\s*:/.test(raw);

  if (!parsed) {
    return (
      <div
        data-testid="question-preview-fallback"
        className="my-3 rounded-lg border border-border bg-muted/40 p-3 text-xs"
      >
        <div className="mb-1.5 flex items-center gap-1.5 font-medium text-muted-foreground">
          <HelpCircle className="size-3.5" />
          <span>{t("doc.question.invalidNotice")}</span>
        </div>
        {!guidePayload && (
          <pre className="m-0 overflow-x-auto rounded bg-muted p-2.5 text-xs">
            <code>{raw}</code>
          </pre>
        )}
      </div>
    );
  }

  const question = [parsed.stem, ...parsed.options].join("\n");
  const ask = (button: HTMLButtonElement, draft: string) => {
    const card = button.closest("[data-study-question]");
    askAboutQuestion?.(question, draft);
    // Docking the assistant rewraps the preceding pages. Keep the exercise
    // visible once, without pinning the document during later replies.
    requestAnimationFrame(() => card?.scrollIntoView?.({ block: "nearest" }));
  };
  const hasAnswer = !guidePayload && Boolean(parsed.answer || parsed.explanation);
  const renderOption = (option: string) => (
    <DocRenderer
      content={option}
      theme={theme}
      autoResolveCitations={false}
      inline
      depth={nextDepth}
      className="text-xs"
    />
  );
  const options = parsed.options.length > 0 && (
    <ul className="my-2 list-none space-y-1.5 pl-0">
      {parsed.options.map((opt, idx) => (
        <li
          key={idx}
          className="rounded border border-border/70 bg-muted/30 px-2.5 py-1.5 text-xs text-foreground"
        >
          {renderOption(opt)}
        </li>
      ))}
    </ul>
  );

  return (
    <div
      data-testid="question-preview-card"
      data-study-question=""
      className="ks-glass-surface my-4 min-w-0 rounded-xl border p-4"
    >
      <div className="mb-2 flex flex-wrap items-center gap-2">
        <span className="inline-flex items-center gap-1 rounded-full bg-primary/10 px-2 py-0.5 text-xs font-medium text-primary">
          <HelpCircle className="size-3.5" />
          {t("doc.question.badge")}
        </span>
        {parsed.type && (
          <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
            {t(`practice.kinds.${parsed.type}`, { defaultValue: parsed.type })}
          </span>
        )}
        {parsed.difficulty !== undefined && (
          <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
            {t(`practice.generate.difficulties.${parsed.difficulty}`, {
              defaultValue: String(parsed.difficulty),
            })}
          </span>
        )}
      </div>

      <div className="my-0 text-sm font-medium text-foreground">
        <DocRenderer content={parsed.stem} theme={theme} autoResolveCitations={false} inline depth={nextDepth} />
      </div>

      {guideNumber ? (
        <GuideQuestion number={guideNumber} options={parsed.options} renderOption={renderOption}>
          {options}
        </GuideQuestion>
      ) : (
        options
      )}

      {hasAnswer && (
        <div className="mt-3 space-y-2">
          <Textarea
            aria-label={t("doc.question.draft")}
            aria-describedby={noteId}
            onChange={askAboutQuestion ? event => setAttempt(event.target.value) : undefined}
            autoComplete="off"
            rows={2}
            className="block resize-y leading-relaxed"
            placeholder={t("doc.question.draftPrompt")}
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs text-muted-foreground" id={noteId}>
              {t(askAboutQuestion ? "doc.question.draftNote" : "doc.question.localNote")}
            </span>
            {askAboutQuestion && (
              <div className="ml-auto flex flex-wrap gap-1">
                <Button type="button" size="sm" variant="ghost"
                  onClick={event => ask(event.currentTarget, "/hint " + t("doc.question.hintPrompt"))}>
                  {t("doc.question.hint")}
                </Button>
                {attempt.trim() && (
                  <Button type="button" size="sm" variant="ghost"
                    onClick={event => ask(event.currentTarget, "/check " + attempt.trim())}>
                    {t("doc.question.check")}
                  </Button>
                )}
              </div>
            )}
            <Button
              type="button"
              variant="subtle"
              size="sm"
              aria-expanded={showAnswer}
              aria-controls={showAnswer ? panelId : undefined}
              onClick={() => setShowAnswer((v) => !v)}
            >
              {showAnswer ? t("doc.question.hideAnswer") : t("doc.question.showAnswer")}
              {showAnswer ? <ChevronUp /> : <ChevronDown />}
            </Button>
          </div>
        </div>
      )}

      {showAnswer && hasAnswer && (
        <div
          data-testid="question-answer-panel"
          id={panelId}
          className="mt-3 space-y-3 rounded-lg bg-primary/5 p-3 text-sm"
        >
          {parsed.answer && (
            <div className="space-y-0.5">
              <span className="text-xs font-semibold text-primary-text">{t("doc.question.answer")}</span>
              <DocRenderer
                content={parsed.answer}
                autoResolveCitations={false}
                inline
                depth={nextDepth}
              />
            </div>
          )}
          {parsed.explanation && (
            <div className="space-y-0.5">
              <span className="text-xs font-semibold text-primary-text">
                {t("doc.question.explanation")}
              </span>
              <DocRenderer
                content={parsed.explanation}
                autoResolveCitations={false}
                inline
                depth={nextDepth}
              />
            </div>
          )}
        </div>
      )}
    </div>
  );
}

const CALLOUT_STYLES: Record<
  CalloutKind,
  {
    icon: typeof Info;
    containerClass: string;
    titleClass: string;
  }
> = {
  note: {
    icon: Info,
    containerClass:
      "border-blue-500/40 bg-blue-500/5 dark:border-blue-400/40 dark:bg-blue-500/10",
    titleClass: "text-blue-700 dark:text-blue-300",
  },
  tip: {
    icon: Lightbulb,
    containerClass:
      "border-emerald-500/40 bg-emerald-500/5 dark:border-emerald-400/40 dark:bg-emerald-500/10",
    titleClass: "text-emerald-700 dark:text-emerald-300",
  },
  important: {
    icon: MessageSquareWarning,
    containerClass:
      "border-violet-500/40 bg-violet-500/5 dark:border-violet-400/40 dark:bg-violet-500/10",
    titleClass: "text-violet-700 dark:text-violet-300",
  },
  warning: {
    icon: AlertTriangle,
    containerClass:
      "border-amber-500/40 bg-amber-500/5 dark:border-amber-400/40 dark:bg-amber-500/10",
    titleClass: "text-amber-800 dark:text-amber-300",
  },
  caution: {
    icon: OctagonAlert,
    containerClass:
      "border-red-500/40 bg-red-500/5 dark:border-red-400/40 dark:bg-red-500/10",
    titleClass: "text-red-700 dark:text-red-300",
  },
};

function extractPlainTextFromReactNode(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractPlainTextFromReactNode).join("");
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return extractPlainTextFromReactNode(node.props.children);
  }
  return "";
}

interface DocCitationContextValue {
  effectiveCitations: Record<string, ResolvedChunk | null>;
  isResolving: boolean;
  onNavigateCitation?: (resolved: ResolvedChunk) => void;
}

const DocCitationContext = createContext<DocCitationContextValue>({
  effectiveCitations: {},
  isResolving: false,
});

function DocCiteNode(
  props: ComponentPropsWithoutRef<"cite"> & {
    "data-ks-cite"?: string;
    "data-chunk-id"?: string;
    "data-label"?: string;
  },
) {
  const { effectiveCitations, isResolving, onNavigateCitation } = useContext(DocCitationContext);
  if (props["data-ks-cite"] === "true") {
    const chunkId = props["data-chunk-id"] ?? "";
    const label = props["data-label"] ?? "";
    const resolved = effectiveCitations[chunkId] ?? null;
    const isPending = isResolving && !(chunkId in effectiveCitations);
    return (
      <CitationLink
        chunkId={chunkId}
        label={label}
        resolved={resolved}
        isLoading={isPending}
        onNavigate={onNavigateCitation}
      />
    );
  }
  return <cite {...props} />;
}

interface DocRenderConfigContextValue {
  review?: ReviewContext;
  reviewPractice?: ReactNode;
  isDark: boolean;
  effectiveDepth: number;
  allowQuestionDirectives: boolean;
  askAboutQuestion?: (question: string, draft: string) => void;
}

const DocRenderConfigContext = createContext<DocRenderConfigContextValue>({
  isDark: false,
  effectiveDepth: 0,
  allowQuestionDirectives: true,
});

function DocAnchorNode({ href, children, ...rest }: ComponentPropsWithoutRef<"a">) {
  const trimmed = href?.trim() ?? "";
  if (!trimmed) {
    return (
      <span data-testid="doc-unsafe-link" className={rest.className}>
        {children}
      </span>
    );
  }
  if (trimmed.startsWith("#")) {
    return (
      <a
        {...rest}
        href={trimmed}
        onClick={(e) => {
          const rawTargetId = trimmed.slice(1);
          if (!rawTargetId) {
            e.preventDefault();
            return;
          }
          let decodedId = rawTargetId;
          try {
            decodedId = decodeURIComponent(rawTargetId);
          } catch {
            // keep rawTargetId
          }
          const targetEl =
            typeof document !== "undefined" ? document.getElementById(decodedId) : null;
          if (targetEl) {
            e.preventDefault();
            targetEl.scrollIntoView?.({ behavior: "smooth", block: "start" });
          } else if (typeof window !== "undefined" && window.location.hash.startsWith("#/")) {
            e.preventDefault();
          }
        }}
      >
        {children}
      </a>
    );
  }
  if (isSafeWebUrl(trimmed)) {
    return (
      <a
        {...rest}
        href={trimmed}
        target="_blank"
        rel="noopener noreferrer"
        data-testid="doc-external-link"
        onClick={(e) => {
          e.preventDefault();
          void openExternalWebUrl(trimmed);
        }}
      >
        {children}
      </a>
    );
  }
  return (
    <span data-testid="doc-unsafe-link" className="text-muted-foreground">
      {children}
    </span>
  );
}

function DocImgNode({ src, alt, ...rest }: ComponentPropsWithoutRef<"img">) {
  const { t } = useTranslation();
  const trimmed = typeof src === "string" ? src.trim() : "";
  if (isAllowedDocImageSrc(trimmed)) {
    return <img {...rest} src={trimmed} alt={alt ?? ""} loading="lazy" />;
  }
  const label = alt?.trim() || trimmed || t("common.untitled");
  if (isSafeWebUrl(trimmed)) {
    return (
      <a
        href={trimmed}
        target="_blank"
        rel="noopener noreferrer"
        data-testid="doc-blocked-external-image"
        onClick={(e) => {
          e.preventDefault();
          void openExternalWebUrl(trimmed);
        }}
        className="ks-glass-surface my-1 inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs text-primary no-underline hover:bg-accent/55 hover:underline"
      >
        <ExternalLink className="size-3.5 shrink-0" />
        <span>{t("doc.externalImageBlocked", { label })}</span>
      </a>
    );
  }
  return (
    <span
      data-testid="doc-blocked-external-image"
      className="ks-glass-surface my-1 inline-flex items-center rounded-lg border px-2.5 py-1 text-xs text-muted-foreground"
    >
      {t("doc.externalImageBlocked", { label })}
    </span>
  );
}

function DocBlockquoteNode(
  props: ComponentPropsWithoutRef<"blockquote"> & {
    "data-callout"?: string;
    "data-callout-title"?: string;
  },
) {
  const { t } = useTranslation();
  const rawKind = props["data-callout"]?.toLowerCase() as CalloutKind | undefined;
  if (rawKind && rawKind in CALLOUT_STYLES) {
    const style = CALLOUT_STYLES[rawKind];
    const Icon = style.icon;
    const customTitle = props["data-callout-title"];
    const title = customTitle?.trim() || t(`doc.callout.${rawKind}`);
    return (
      <div
        data-testid={`doc-callout-${rawKind}`}
        data-callout={rawKind}
        className={cn("my-3 rounded-lg border border-l-4 px-4 py-3", style.containerClass)}
      >
        <div className={cn("mb-1 flex items-center gap-2 text-xs font-semibold", style.titleClass)}>
          <Icon className="size-4 shrink-0" />
          <span>{title}</span>
        </div>
        <div className="text-sm text-foreground [&>p:first-child]:mt-0 [&>p:last-child]:mb-0">
          {props.children}
        </div>
      </div>
    );
  }
  return <blockquote {...props} />;
}

function DocPreNode(props: ComponentPropsWithoutRef<"pre">) {
  const { isDark, effectiveDepth, allowQuestionDirectives } = useContext(DocRenderConfigContext);
  const childArray = Children.toArray(props.children);
  if (
    childArray.length === 1 &&
    isValidElement<{ className?: string; children?: ReactNode }>(childArray[0])
  ) {
    const codeEl: ReactElement<{ className?: string; children?: ReactNode }> = childArray[0];
    const codeClass = codeEl.props.className ?? "";
    const rawCode = extractPlainTextFromReactNode(codeEl.props.children).replace(/\n$/, "");

    if (codeClass.split(/\s+/).includes("language-math")) {
      return <span key={rawCode} data-ks-formula={rawCode} data-display="1" />;
    }
    if (/\blanguage-mermaid\b/.test(codeClass)) {
      return <MermaidBlock code={rawCode} isDark={isDark} />;
    }
    if (allowQuestionDirectives && /\blanguage-ks-question\b/.test(codeClass)) {
      return <QuestionPreviewCard key={rawCode} raw={rawCode} depth={effectiveDepth} />;
    }
  }
  return <pre {...props} />;
}

const DocSectionNode: NonNullable<Components["section"]> = ({ node: _node, ...props }) => {
  const { review, reviewPractice, effectiveDepth } = useContext(DocRenderConfigContext);
  const attrs = props as Record<string, unknown>;
  const order = attrs["data-guide-order"];
  if (review && typeof order === "string") {
    if (review.meta.kind !== "general") return <>{props.children}</>;
    return (
      <GuideDocument
        key={review.artifactId}
        artifactId={review.artifactId}
        entries={JSON.parse(order)}
        practice={reviewPractice}
      >
        {props.children}
      </GuideDocument>
    );
  }
  const raw = attrs["data-guide-raw"];
  if (review && typeof raw === "string") {
    return (
      <QuestionPreviewCard
        raw={raw}
        depth={effectiveDepth}
        guideNumber={Number(attrs["data-guide-number"])}
      />
    );
  }
  const marker = attrs["data-review-keys"];
  if (!review || typeof marker !== "string") return <section {...props} />;
  // The remark plugin creates this attribute exclusively for validated string arrays.
  const keys = JSON.parse(marker) as string[];
  return <ReviewSourceBlock review={review} keys={keys} />;
};

const DOC_MARKDOWN_COMPONENTS: Components = {
  section: DocSectionNode,
  a: DocAnchorNode,
  img: DocImgNode,
  blockquote: DocBlockquoteNode,
  pre: DocPreNode,
  cite: DocCiteNode,
};

const STUDY_COMPONENTS: Components = {
  ...DOC_MARKDOWN_COMPONENTS,
  input: ({ type, checked }) => type === "checkbox"
    ? <input type="checkbox" data-study-task="" defaultChecked={Boolean(checked)} />
    : null,
};

// In a whole course, expanding every formula into a React tree up front
// can produce hundreds of thousands of nodes before the first paint.
const LONG_STUDY_COMPONENTS: Components = {
  ...STUDY_COMPONENTS,
  code: ({ node: _node, className, children, ...rest }) => {
    const names = className?.split(/\s+/) ?? [];
    if (!names.some(name => ["language-math", "math-inline", "math-display"].includes(name))) {
      return <code className={className} {...rest}>{children}</code>;
    }
    const tex = extractPlainTextFromReactNode(children);
    return <span key={tex} data-ks-formula={tex} data-display={names.includes("math-display") ? "1" : undefined} />;
  },
};

export function DocRenderer({
  review: reading,
  reviewPractice,
  content,
  citations,
  autoResolveCitations = true,
  inline = false,
  theme,
  className,
  onNavigateCitation,
  enableSelectionMenu = false,
  interactiveTasks = false,
  selectionContext,
  depth,
}: DocRendererProps) {
  const { i18n } = useTranslation();
  const inheritedDepth = useContext(DocRenderDepthContext);
  const parentCitations = useContext(DocCitationContext);
  const effectiveDepth = depth ?? inheritedDepth;
  const review = !inline && effectiveDepth === 0 ? reading : undefined;
  const allowReview = Boolean(review);
  const allowQuestionDirectives = effectiveDepth < MAX_DOC_RENDER_DEPTH;
  const isDark = useDocumentDark(theme);
  const openTutor = useTutorDrawerStore((s) => s.openTutor);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [flashcardSeed, setFlashcardSeed] = useState<{ front: string; back: string } | null>(null);

  const normalizedContent = useMemo(() => normalizeKnowStarMarkdown(content), [content]);
  const study = interactiveTasks && effectiveDepth === 0;
  const longStudy = study && normalizedContent.length >= 80_000 && typeof IntersectionObserver !== "undefined";

  const [fetchedMap, setFetchedMap] = useState<Record<string, ResolvedChunk | null>>({});
  const [resolving, setResolving] = useState(false);
  const extractedIdsRef = useRef<string[]>([]);
  const inFlightCitationIdsRef = useRef<Set<string>>(new Set());
  const pendingResolveBatchRef = useRef<{
    key: string;
    timer: ReturnType<typeof setTimeout>;
  } | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (pendingResolveBatchRef.current) {
        clearTimeout(pendingResolveBatchRef.current.timer);
        pendingResolveBatchRef.current = null;
      }
    };
  }, []);

  const handleExtractedCitations = useCallback((ids: string[]) => {
    extractedIdsRef.current = ids;
  }, []);

  const remarkPlugins = useMemo<ComponentProps<typeof ReactMarkdown>["remarkPlugins"]>(
    () => [
      remarkGfm,
      remarkMath,
      ...(allowQuestionDirectives ? [remarkQuestionDirectives] : []),
      ...(allowReview ? [remarkReviewSources] : []),
      remarkGitHubCallouts,
      [remarkKnowStarCitations, { onExtractIds: handleExtractedCitations }],
    ],
    [allowQuestionDirectives, allowReview, handleExtractedCitations],
  );

  useLayoutEffect(() => {
    if (longStudy && containerRef.current) return typesetLongDocument(containerRef.current);
  }, [normalizedContent, longStudy, remarkPlugins]);

  useEffect(() => {
    if (!autoResolveCitations) {
      if (pendingResolveBatchRef.current) {
        clearTimeout(pendingResolveBatchRef.current.timer);
        pendingResolveBatchRef.current = null;
      }
      setResolving(false);
      return;
    }

    const docCitationIds = extractedIdsRef.current;
    const uniqueMissingSorted =
      docCitationIds.length === 0
        ? []
        : Array.from(
            new Set(
              docCitationIds.filter(
                (id) =>
                  citations?.[id] === undefined &&
                  !(id in fetchedMap) &&
                  !inFlightCitationIdsRef.current.has(id),
              ),
            ),
          ).sort();

    if (uniqueMissingSorted.length === 0) {
      if (pendingResolveBatchRef.current) {
        clearTimeout(pendingResolveBatchRef.current.timer);
        pendingResolveBatchRef.current = null;
      }
      if (inFlightCitationIdsRef.current.size === 0) {
        setResolving(false);
      }
      return;
    }

    const batchKey = uniqueMissingSorted.join("\u0000");
    if (pendingResolveBatchRef.current?.key === batchKey) {
      return;
    }

    if (pendingResolveBatchRef.current) {
      clearTimeout(pendingResolveBatchRef.current.timer);
      pendingResolveBatchRef.current = null;
    }

    const timer = setTimeout(() => {
      pendingResolveBatchRef.current = null;
      if (!mountedRef.current) return;
      setResolving(true);
      for (const id of uniqueMissingSorted) {
        inFlightCitationIdsRef.current.add(id);
      }

      api
        .chunksResolve(uniqueMissingSorted)
        .then((resolvedList) => {
          if (!mountedRef.current) return;
          const list = resolvedList ?? [];
          const byId = new Map(list.map((c) => [c.chunkId, c]));
          setFetchedMap((prev) => {
            const next = { ...prev };
            for (const id of uniqueMissingSorted) {
              next[id] = byId.get(id) ?? null;
            }
            return next;
          });
        })
        .catch(() => {
          if (!mountedRef.current) return;
          setFetchedMap((prev) => {
            const next = { ...prev };
            for (const id of uniqueMissingSorted) {
              next[id] = null;
            }
            return next;
          });
        })
        .finally(() => {
          for (const id of uniqueMissingSorted) {
            inFlightCitationIdsRef.current.delete(id);
          }
          if (
            mountedRef.current &&
            inFlightCitationIdsRef.current.size === 0 &&
            !pendingResolveBatchRef.current
          ) {
            setResolving(false);
          }
        });
    }, CHUNKS_RESOLVE_DEBOUNCE_MS);
    pendingResolveBatchRef.current = {
      key: batchKey,
      timer,
    };
  }, [autoResolveCitations, citations, fetchedMap, normalizedContent]);

  const effectiveCitations = useMemo(() => {
    // Inline self-checks share the enclosing document's resolved sources.
    // A whole course may have over a thousand source entries and thousands
    // of options. Only allocate a new lookup when this fragment adds entries.
    if (!citations && !Object.keys(fetchedMap).length) return parentCitations.effectiveCitations;
    const merged: Record<string, ResolvedChunk | null> = { ...parentCitations.effectiveCitations };
    for (const [k, v] of Object.entries(fetchedMap)) {
      merged[k] = v;
    }
    if (citations) {
      for (const [k, v] of Object.entries(citations)) {
        merged[k] = v;
      }
    }
    return merged;
  }, [citations, fetchedMap, parentCitations.effectiveCitations]);

  const citationCtx = useMemo<DocCitationContextValue>(
    () => ({
      effectiveCitations,
      isResolving: (autoResolveCitations && resolving) || parentCitations.isResolving,
      onNavigateCitation: onNavigateCitation ?? parentCitations.onNavigateCitation,
    }),
    [autoResolveCitations, effectiveCitations, onNavigateCitation, parentCitations, resolving],
  );

  const scopeKind = selectionContext?.planId
    ? "plan"
    : selectionContext?.materialId
      ? "material"
      : selectionContext?.courseId
        ? "course"
        : "global";
  const scopeId =
    selectionContext?.planId || selectionContext?.materialId || selectionContext?.courseId || null;

  const askTutor = useCallback((selectionText: string, draftPrompt: string) => {
    openTutor({
      scopeType: scopeKind,
      scopeId,
      materialId: selectionContext?.materialId ?? null,
      artifactId: selectionContext?.artifactId ?? null,
      selectionText,
      label: selectionContext?.label ?? null,
    }, { draftPrompt });
  }, [openTutor, scopeKind, scopeId, selectionContext]);

  const renderConfigCtx = useMemo<DocRenderConfigContextValue>(
    () => ({
      isDark,
      effectiveDepth,
      allowQuestionDirectives,
      review,
      reviewPractice,
      askAboutQuestion: !inline && effectiveDepth === 0 && selectionContext?.artifactId ? askTutor : undefined,
    }),
    [allowQuestionDirectives, askTutor, effectiveDepth, inline, isDark, review, reviewPractice, selectionContext?.artifactId],
  );

  const handleSelectionAction = useCallback(
    (action: SelectionActionType, selectedText: string) => {
      if (action === "addFlashcard") {
        setFlashcardSeed({ front: selectedText, back: "" });
        return;
      }
      askTutor(selectedText, buildSelectionPrompt(action, selectedText, i18n.language));
    },
    [askTutor, i18n.language],
  );

  return (
    <DocRenderDepthContext.Provider value={effectiveDepth}>
      <DocRenderConfigContext.Provider value={renderConfigCtx}>
        <DocCitationContext.Provider value={citationCtx}>
          <div
            ref={containerRef}
            className={cn("ks-prose", inline && "ks-prose-inline", longStudy && review && "ks-course-guide", className)}
            data-testid="doc-renderer"
          >
            <MemoizedMarkdown
              content={normalizedContent}
              remarkPlugins={remarkPlugins}
              components={longStudy ? LONG_STUDY_COMPONENTS : study ? STUDY_COMPONENTS : DOC_MARKDOWN_COMPONENTS}
            />
            {enableSelectionMenu && !inline && (
              <>
                <SelectionActionMenu
                  containerRef={containerRef}
                  scopeKind={scopeKind}
                  scopeId={scopeId}
                  onAction={handleSelectionAction}
                />
                <FlashcardQuickModal
                  isOpen={Boolean(flashcardSeed)}
                  onClose={() => setFlashcardSeed(null)}
                  initialFront={flashcardSeed?.front ?? ""}
                  initialBack={flashcardSeed?.back ?? ""}
                  courseId={selectionContext?.courseId ?? null}
                  materialId={selectionContext?.materialId ?? null}
                  planId={selectionContext?.planId ?? null}
                />
              </>
            )}
          </div>
        </DocCitationContext.Provider>
      </DocRenderConfigContext.Provider>
    </DocRenderDepthContext.Provider>
  );
}
