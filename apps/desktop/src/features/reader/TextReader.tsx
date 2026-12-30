import { DocExcerpt } from "@/components/DocExcerpt";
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
import { mathOptions, rehypeStudyMath } from "@/components/studyMath";
import "katex/dist/katex.min.css";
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
  rehypeStudyMath,
  [rehypeKatex, mathOptions],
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
  restoreRatio?: number;
  onScrollRatio?: (ratio: number) => void;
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
  restoreRatio,
  onScrollRatio,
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
    if (restoreRatio !== undefined) {
      root.scrollTop = restoreRatio * Math.max(0, root.scrollHeight - root.clientHeight);
      return;
    }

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
    if (currentPage === 1 && !activeSectionId && !activeCitation && scrollNonce) {
      root.scrollTop = 0;
    } else if (target && typeof target.scrollIntoView === "function") {
      target.scrollIntoView({ behavior: "smooth", block: kind === "txt" ? "nearest" : "start" });
    }
  }, [activeCitation, activeSection, activeSectionId, currentPage, kind, restoreRatio, scrollNonce]);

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
      onScroll={event => {
        const root = event.currentTarget;
        const extent = root.scrollHeight - root.clientHeight;
        if (extent > 0) onScrollRatio?.(Math.max(0, Math.min(1, root.scrollTop / extent)));
      }}
      className="ks-scroll-stable h-full overflow-y-auto p-3 @min-[620px]/document:p-6"
      data-testid="text-reader"
    >
      <div className="mx-auto w-full min-w-0 max-w-[52rem] space-y-4">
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
                {activeCitation.sectionTitle && <> · <DocExcerpt text={activeCitation.sectionTitle} /></>} ·{" "}
                {t("doc.citation.page", { page: activeCitation.pageStart })}
              </span>
            </div>
            <p className="leading-relaxed text-foreground"><DocExcerpt text={activeCitation.snippet} /></p>
          </div>
        )}

        {sections.length > 0 && (
          <div className="ks-segments max-h-32 overflow-y-auto">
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
                  aria-pressed={isSelected}
                  className="max-w-full text-left [overflow-wrap:anywhere]"
                >
                  <DocExcerpt text={sec.title} /> · {t("doc.citation.page", { page: sec.pageStart })}
                </button>
              );
            })}
          </div>
        )}

        {textContent?.trim() ? (
          kind === "txt" ? (
            <pre className="ks-reading-prose select-text whitespace-pre-wrap font-mono [overflow-wrap:anywhere]">
              {renderHighlightedPre(textContent, activeCitation?.snippet)}
            </pre>
          ) : (
            <div className="ks-prose ks-reading-prose select-text [overflow-wrap:anywhere]">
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
