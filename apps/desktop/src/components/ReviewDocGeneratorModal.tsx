import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { BookOpenCheck, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ReviewDocGeneratorForm } from "@/components/ReviewDocGeneratorForm";
import { Button } from "@/components/ui/button";
import type { ReviewStyle } from "@/lib/reviewIpc";
import type { PersonalBase } from "./review/PersonalOptions";
import type { Material, TaskView } from "@/lib/ipc";

export interface ReviewDocGeneratorModalProps {
  isOpen: boolean;
  onClose: () => void;
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  scopeLabel?: string | null;
  materials: Material[];
  initialGoalHint?: string;
  initialStyle?: ReviewStyle;
  base?: PersonalBase;
  onTaskStarted?: (task: TaskView) => void;
}

export function ReviewDocGeneratorModal({
  isOpen,
  onClose,
  scopeKind,
  scopeId,
  scopeLabel,
  materials,
  initialGoalHint = "",
  initialStyle,
  base,
  onTaskStarted,
}: ReviewDocGeneratorModalProps) {
  const { t } = useTranslation();
  const [starting, setStarting] = useState(false);

  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !starting) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, onClose, starting]);

  if (!isOpen) {
    return null;
  }

  const title = t(base ? "review.v1.appendPersonal" : "review.studyGuide.title");
  const modal = (
    <div
      data-testid="review-doc-generator-modal"
      role="dialog"
      aria-modal="true"
      aria-label={title}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget && !starting) {
          onClose();
        }
      }}
    >
      <div className="ks-glass-dense flex max-h-[90vh] w-full max-w-3xl has-[[data-compare-transcript]]:max-w-6xl flex-col overflow-hidden rounded-2xl border shadow-2xl">
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b px-5 py-4">
          <div className="min-w-0 space-y-1">
            <div className="flex items-center gap-2">
              <BookOpenCheck className="size-5 shrink-0 text-primary" />
              <h2 className="truncate text-base font-semibold text-foreground">
                {title}
                {scopeLabel ? ` · ${scopeLabel}` : ""}
              </h2>
            </div>
            <p className="text-xs text-muted-foreground">
              {t(base ? "review.v1.appendHint" : "review.studyGuide.desc")}
            </p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={starting}
            onClick={onClose}
            data-testid="review-doc-modal-close"
          >
            <X className="size-4" />
          </Button>
        </div>

        <ReviewDocGeneratorForm
          active={isOpen}
          layout="modal"
          scopeKind={scopeKind}
          scopeId={scopeId}
          materials={materials}
          initialGoalHint={initialGoalHint}
          initialStyle={initialStyle}
          base={base}
          onNavigateAway={onClose}
          onCancel={onClose}
          onStartingChange={setStarting}
          onTaskStarted={(task) => {
            onTaskStarted?.(task);
            onClose();
          }}
        />
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(modal, document.body) : modal;
}
