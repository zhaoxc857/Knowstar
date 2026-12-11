import { useCallback, useEffect, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import {
  BookmarkPlus,
  Compass,
  FilePlus2,
  HelpCircle,
  Languages,
  Lightbulb,
  MessageSquare,
  Sigma,
  Sparkles,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { cn } from "@/lib/utils";

export type SelectionActionType =
  | "explain"
  | "example"
  | "quiz"
  | "followUp"
  | "addFlashcard"
  | "translateAcademic"
  | "explainFormula"
  | "saveResearchNote";

export interface SelectionActionMenuProps {
  containerRef: RefObject<HTMLElement | null>;
  disabled?: boolean;
  enableResearchActions?: boolean;
  scopeKind?: string | null;
  scopeId?: string | null;
  onAction: (action: SelectionActionType, selectedText: string) => void;
  onGuidedWalkthrough?: (selectedText: string) => void;
  className?: string;
}

interface MenuState {
  text: string;
  top: number;
  left: number;
}

function isNodeInsideContainer(node: Node | null, container: HTMLElement): boolean {
  if (!node) return false;
  return container === node || container.contains(node);
}

export function SelectionActionMenu({
  containerRef,
  disabled = false,
  enableResearchActions = false,
  scopeKind,
  scopeId,
  onAction,
  onGuidedWalkthrough,
  className,
}: SelectionActionMenuProps) {
  const { t } = useTranslation();
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [walkthroughText, setWalkthroughText] = useState<string | null>(null);

  const updateSelectionMenu = useCallback(() => {
    if (disabled || typeof window === "undefined") {
      setMenu(null);
      return;
    }

    const container = containerRef.current;
    if (!container) {
      setMenu(null);
      return;
    }

    const selection = window.getSelection();
    if (!selection || selection.rangeCount === 0 || selection.isCollapsed) {
      setMenu(null);
      return;
    }

    const text = selection.toString().trim();
    if (!text) {
      setMenu(null);
      return;
    }

    const range = selection.getRangeAt(0);
    const anchorIn = isNodeInsideContainer(selection.anchorNode, container);
    const focusIn = isNodeInsideContainer(selection.focusNode, container);
    if (!anchorIn || !focusIn) {
      setMenu(null);
      return;
    }

    const rect = range.getBoundingClientRect();
    const containerRect = container.getBoundingClientRect();
    const hasRect = rect.width > 0 || rect.height > 0 || rect.top > 0 || rect.left > 0;
    const anchorTop = hasRect ? rect.top : containerRect.top + 48;
    const anchorLeft = hasRect ? rect.left + rect.width / 2 : containerRect.left + 180;

    const maxWidth = typeof window !== "undefined" ? window.innerWidth : 1024;
    const maxHeight = typeof window !== "undefined" ? window.innerHeight : 768;
    const clampedLeft = Math.min(Math.max(180, anchorLeft), Math.max(180, maxWidth - 180));
    const top = anchorTop > 64 ? anchorTop - 48 : Math.min(maxHeight - 56, (hasRect ? rect.bottom : anchorTop) + 8);

    setMenu({
      text,
      top,
      left: clampedLeft,
    });
  }, [containerRef, disabled]);

  useEffect(() => {
    if (disabled) {
      setMenu(null);
      return;
    }

    const container = containerRef.current;
    if (!container) return;

    const handleMouseUp = () => {
      window.setTimeout(updateSelectionMenu, 0);
    };
    const handleKeyUp = () => {
      updateSelectionMenu();
    };
    const handleSelectionChange = () => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.toString().trim()) {
        setMenu(null);
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setMenu(null);
      }
    };

    container.addEventListener("mouseup", handleMouseUp);
    container.addEventListener("keyup", handleKeyUp);
    document.addEventListener("selectionchange", handleSelectionChange);
    window.addEventListener("keydown", handleKeyDown);
    window.addEventListener("scroll", updateSelectionMenu, true);

    return () => {
      container.removeEventListener("mouseup", handleMouseUp);
      container.removeEventListener("keyup", handleKeyUp);
      document.removeEventListener("selectionchange", handleSelectionChange);
      window.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("scroll", updateSelectionMenu, true);
    };
  }, [containerRef, disabled, updateSelectionMenu]);

  if (!menu && !walkthroughText) return null;

  const handleTrigger = (action: SelectionActionType) => {
    if (!menu) return;
    const selectedText = menu.text;
    setMenu(null);
    onAction(action, selectedText);
  };

  const handleGuidedWalkthrough = () => {
    if (!menu) return;
    const selectedText = menu.text;
    setMenu(null);
    if (onGuidedWalkthrough) {
      onGuidedWalkthrough(selectedText);
      return;
    }
    setWalkthroughText(selectedText);
  };

  const content = (
    <>
      {menu && (
        <div
          role="toolbar"
          aria-label={t("tutor.selectionLabel")}
          data-testid="selection-action-menu"
          style={{
            top: `${menu.top}px`,
            left: `${menu.left}px`,
            transform: "translateX(-50%)",
          }}
          className={cn(
            "ks-glass-dense fixed z-50 flex flex-wrap items-center gap-1 rounded-xl border p-1",
            className,
          )}
          onMouseDown={(e) => e.preventDefault()}
        >
          <button
            type="button"
            data-testid="selection-action-explain"
            onClick={() => handleTrigger("explain")}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
          >
            <Sparkles className="size-3.5 text-primary" />
            {t("reader.selection.explain")}
          </button>
          <button
            type="button"
            data-testid="selection-action-example"
            onClick={() => handleTrigger("example")}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
          >
            <Lightbulb className="size-3.5 text-amber-500" />
            {t("reader.selection.example")}
          </button>
          <button
            type="button"
            data-testid="selection-action-quiz"
            onClick={() => handleTrigger("quiz")}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
          >
            <HelpCircle className="size-3.5 text-emerald-600 dark:text-emerald-400" />
            {t("reader.selection.quiz")}
          </button>
          <button
            type="button"
            data-testid="selection-action-followup"
            onClick={() => handleTrigger("followUp")}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
          >
            <MessageSquare className="size-3.5 text-primary" />
            {t("reader.selection.followUp")}
          </button>
          <button
            type="button"
            data-testid="selection-action-socratic-walkthrough"
            onClick={handleGuidedWalkthrough}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-amber-700 transition-colors hover:bg-amber-500/10 dark:text-amber-300"
          >
            <Compass className="size-3.5" />
            {t("agentsLearning.guidedWalkthroughTrigger")}
          </button>
          <div className="mx-0.5 h-4 w-px bg-border" />
          <button
            type="button"
            data-testid="selection-action-flashcard"
            onClick={() => handleTrigger("addFlashcard")}
            className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-primary transition-colors hover:bg-primary/10"
          >
            <BookmarkPlus className="size-3.5" />
            {t("reader.selection.addFlashcard")}
          </button>
          {enableResearchActions && (
            <>
              <div className="mx-0.5 h-4 w-px bg-border" />
              <button
                type="button"
                data-testid="selection-action-translate-academic"
                onClick={() => handleTrigger("translateAcademic")}
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
              >
                <Languages className="size-3.5 text-sky-600 dark:text-sky-400" />
                {t("reader.selection.translateAcademic")}
              </button>
              <button
                type="button"
                data-testid="selection-action-explain-formula"
                onClick={() => handleTrigger("explainFormula")}
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-foreground transition-colors hover:bg-accent"
              >
                <Sigma className="size-3.5 text-violet-600 dark:text-violet-400" />
                {t("reader.selection.explainFormula")}
              </button>
              <button
                type="button"
                data-testid="selection-action-save-note"
                onClick={() => handleTrigger("saveResearchNote")}
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-emerald-700 transition-colors hover:bg-emerald-500/10 dark:text-emerald-300"
              >
                <FilePlus2 className="size-3.5" />
                {t("reader.selection.saveResearchNote")}
              </button>
            </>
          )}
        </div>
      )}

      {walkthroughText && (
        <SpecializedAgentModal
          isOpen={Boolean(walkthroughText)}
          onClose={() => setWalkthroughText(null)}
          agentId="socratic-coach"
          scopeKind={
            scopeId === "__research_library__" ||
            (scopeKind === "course" && scopeId === "__research_library__")
              ? "global"
              : (scopeKind ?? "global")
          }
          scopeId={scopeId === "__research_library__" ? null : (scopeId ?? null)}
          selectedText={walkthroughText}
          title={t("agentsLearning.guidedWalkthroughTrigger")}
        />
      )}
    </>
  );

  if (typeof document !== "undefined" && document.body) {
    return createPortal(content, document.body);
  }
  return content;
}
