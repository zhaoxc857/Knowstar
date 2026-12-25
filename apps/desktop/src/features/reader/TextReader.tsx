import {
  createContext,
  Fragment,
  useContext,
  useEffect,
  useMemo,
  useRef,
  type ComponentProps,
  type ReactNode,
} from "react";
import { BookmarkCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import ReactMarkdown, { type Components } from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import { normalizeKnowStarMarkdown } from "@/components/docPlugins";
import { SelectionActionMenu, type SelectionActionType } from "@/components/SelectionActionMenu";
import type { MaterialKind, SectionNode } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { findDeepestSection } from "./OutlineSidebar";

const TEXT_READER_REMARK_PLUGINS: ComponentProps<typeof ReactMarkdown>["remarkPlugins"] = [
  remarkGfm,
  remarkMath,
];

const TEXT_READER_REHYPE_PLUGINS: ComponentProps<typeof ReactMarkdown>["rehypePlugins"] = [
  [rehypeKatex, { strict: false, throwOnError: false }],
];

export interface TextCitationHighlight {
  chunkId: string;
  sectionId?: string | null;
  sectionTitle?: string;
  pageStart: number;
  pageEnd: number;
  snippet: string;
}

interface TextReaderProps {
  kind: MaterialKind;
  textContent: string | null | undefined;
  sections: SectionNode[];
  currentPage: number;
  activeSectionId?: string | null;
  activeCitation?: TextCitationHighlight | null;
  scrollNonce?: number;
  onSelectSection?: (section: SectionNode) => void;
  enableSelectionMenu?: boolean;
  scopeKind?: string | null;
  scopeId?: string | null;
  onSelectionAction?: (action: SelectionActionType, selectedText: string) => void;
}

function normalizeHeading(text: string): string {
  return text.trim().toLowerCase().replace(/\s+/g, " ");
}

function escapeCssAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replace(/["\\]/g, "\\$&");
}

interface HeadingContextValue {
  sectionByTitle: Map<string, SectionNode>;
  activeSectionId: string | null;
}

const HeadingContext = createContext<HeadingContextValue>({
  sectionByTitle: new Map(),
  activeSectionId: null,
});

function createHeadingRenderer(Tag: "h1" | "h2" | "h3" | "h4") {
  return function TextReaderHeading({ children }: { children?: ReactNode }) {
    const { sectionByTitle, activeSectionId } = useContext(HeadingContext);
    const raw = normalizeHeading(extractNodeText(children));
    const matched = sectionByTitle.get(raw);
    const isHighlighted = Boolean(matched && activeSectionId === matched.id);

    return (
      <Tag
        data-section-id={matched?.id}
        data-page-start={matched?.pageStart}
        className={cn(
          "scroll-mt-4 transition-colors",
          isHighlighted && "rounded-md bg-primary/15 px-2 py-0.5 ring-1 ring-primary/40",
        )}
      >
        {children}
      </Tag>
    );
  };
}

function extractNodeText(children: unknown): string {
  if (typeof children === "string" || typeof children === "number") return String(children);
  if (Array.isArray(children)) return children.map(extractNodeText).join("");
  if (children && typeof children === "object" && "props" in children) {
    return extractNodeText((children as { props?: { children?: unknown } }).props?.children);
  }
  return "";
}

function renderHighlightedPre(text: string, snippet?: string | null) {
  const needle = snippet?.trim();
  if (!needle || needle.length < 4) return text;
  const idx = text.toLowerCase().indexOf(needle.toLowerCase());
  if (idx === -1) return text;

  const before = text.slice(0, idx);
  const matched = text.slice(idx, idx + needle.length);
  const after = text.slice(idx + needle.length);

  return (
    <Fragment>
      {before}
      <mark className="rounded bg-amber-300/60 px-0.5 text-foreground dark:bg-amber-500/40">
        {matched}
      </mark>
      {after}
    </Fragment>
  );
}

export function TextReader({
  kind,
  textContent,
  sections,
  currentPage,
  activeSectionId,
  activeCitation = null,
  scrollNonce = 0,
  onSelectSection,
  enableSelectionMenu = false,
  scopeKind,
  scopeId,
  onSelectionAction,
}: TextReaderProps) {
  const { t } = useTranslation();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const citationHighlightRef = useRef<HTMLDivElement | null>(null);

  const activeSection = useMemo(() => {
    const targetSectionId = activeSectionId ?? activeCitation?.sectionId ?? null;
    if (targetSectionId) {
      const exact = sections.find((s) => s.id === targetSectionId);
      if (exact) return exact;
    }
    return findDeepestSection(sections, currentPage);
  }, [activeCitation?.sectionId, activeSectionId, currentPage, sections]);

  useEffect(() => {
    const root = containerRef.current;
    if (!root) return;

    let target: Element | null = null;
    if (activeSection) {
      target = root.querySelector(`[data-section-id="${escapeCssAttr(activeSection.id)}"]`);
    }
    if (!target) {
      target = root.querySelector(
        `[data-page-start="${escapeCssAttr(String(currentPage))}"]`,
      );
    }
    if (!target && activeCitation) {
      target = citationHighlightRef.current;
    }
    if (target && typeof target.scrollIntoView === "function") {
      target.scrollIntoView({ behavior: "smooth", block: kind === "txt" ? "nearest" : "start" });
    }
  }, [activeCitation, activeSection, currentPage, kind, scrollNonce]);

  const sectionByTitle = useMemo(() => {
    const map = new Map<string, SectionNode>();
    for (const sec of sections) {
      const key = normalizeHeading(sec.title);
      if (!map.has(key)) map.set(key, sec);
    }
    return map;
  }, [sections]);

  const markdownComponents = useMemo<Components>(
    () => ({
      h1: createHeadingRenderer("h1"),
      h2: createHeadingRenderer("h2"),
      h3: createHeadingRenderer("h3"),
      h4: createHeadingRenderer("h4"),
    }),
    [],
  );

  const headingContextValue = useMemo<HeadingContextValue>(
    () => ({
      sectionByTitle,
      activeSectionId: activeSection?.id ?? null,
    }),
    [activeSection?.id, sectionByTitle],
  );

  const normalizedText = useMemo(
    () => (kind !== "txt" && textContent ? normalizeKnowStarMarkdown(textContent) : ""),
    [kind, textContent],
  );

  if (!textContent?.trim() && sections.length === 0) {
    return (
      <div
        data-testid="text-empty"
        className="flex h-full items-center justify-center p-8 text-sm text-muted-foreground"
      >
        {t("reader.textEmpty")}
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      className="ks-scroll-stable h-full overflow-y-auto p-3 @min-[620px]/document:p-6"
      data-testid="text-reader"
    >
      <div className="mx-auto w-full min-w-0 max-w-3xl space-y-6">
        {activeCitation && (
          <div
            ref={citationHighlightRef}
            data-testid="text-citation-highlight"
            className="rounded-lg border border-amber-500/50 bg-amber-500/10 p-3.5 text-xs"
          >
            <div className="mb-1 flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200">
              <BookmarkCheck className="size-3.5 shrink-0" />
              <span>
                {t("reader.citationHighlight")}
                {activeCitation.sectionTitle ? ` · ${activeCitation.sectionTitle}` : ""} ·{" "}
                {t("doc.citation.page", { page: activeCitation.pageStart })}
              </span>
            </div>
            <p className="leading-relaxed text-foreground">{activeCitation.snippet}</p>
          </div>
        )}

        {sections.length > 0 && (
          <div className="ks-glass-dense flex max-h-32 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-border p-3">
            {sections.map((sec) => {
              const isSelected = activeSection?.id === sec.id;
              return (
                <button
                  key={sec.id}
                  type="button"
                  data-section-anchor={sec.id}
                  data-section-id={kind === "txt" ? sec.id : undefined}
                  data-page-start={kind === "txt" ? sec.pageStart : undefined}
                  onClick={() => onSelectSection?.(sec)}
                  className={cn(
                    "max-w-full rounded-md border px-2.5 py-1 text-xs [overflow-wrap:anywhere] transition-colors",
                    isSelected
                      ? "ks-glass-pill border-primary bg-primary/15 font-medium text-primary"
                      : "ks-glass-surface text-muted-foreground hover:text-foreground",
                  )}
                >
                  {sec.title} · {t("doc.citation.page", { page: sec.pageStart })}
                </button>
              );
            })}
          </div>
        )}

        {textContent?.trim() ? (
          kind === "txt" ? (
            <pre className="ks-glass-dense select-text whitespace-pre-wrap rounded-xl border border-border p-4 [overflow-wrap:anywhere] @min-[620px]/document:p-6 font-mono text-sm leading-7">
              {renderHighlightedPre(textContent, activeCitation?.snippet)}
            </pre>
          ) : (
            <div className="ks-prose ks-glass-dense select-text rounded-xl border border-border p-4 [overflow-wrap:anywhere] @min-[620px]/document:p-6">
              <HeadingContext.Provider value={headingContextValue}>
                <ReactMarkdown
                  remarkPlugins={TEXT_READER_REMARK_PLUGINS}
                  rehypePlugins={TEXT_READER_REHYPE_PLUGINS}
                  components={markdownComponents}
                >
                  {normalizedText}
                </ReactMarkdown>
              </HeadingContext.Provider>
            </div>
          )
        ) : (
          <div
            data-testid="text-empty"
            className="ks-glass-surface rounded-2xl border p-6 text-center text-sm text-muted-foreground"
          >
            {t("reader.textEmpty")}
          </div>
        )}
      </div>
      {enableSelectionMenu && onSelectionAction && (
        <SelectionActionMenu
          containerRef={containerRef}
          scopeKind={scopeKind}
          scopeId={scopeId}
          onAction={onSelectionAction}
        />
      )}
    </div>
  );
}
