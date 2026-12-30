import { useRef, useState } from "react";
import { Ellipsis, Pencil, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

interface CardActionsProps {
  title: string;
  onEdit: () => void;
  onRequestDelete: () => void;
  deleting: boolean;
}

export function CardActions({ title, onEdit, onRequestDelete, deleting }: CardActionsProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const toggle = useRef<HTMLButtonElement>(null);

  function close() {
    toggle.current?.focus();
    setOpen(false);
  }

  return (
    <div
      className="flex min-w-0 flex-row-reverse flex-wrap items-center gap-1"
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false);
      }}
      onKeyDown={(event) => {
        if (open && event.key === "Escape") {
          event.preventDefault();
          close();
        }
      }}
    >
      <Button
        type="button"
        ref={toggle}
        variant={open ? "secondary" : "ghost"}
        size="icon"
        aria-label={`${t("layout.moreActions")} · ${title}`}
        title={t("layout.moreActions")}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Ellipsis className="size-4" />
      </Button>
      {open && (
        <div className="flex flex-wrap items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => { close(); onEdit(); }}
          >
            <Pencil className="size-3.5" />
            {t("common.edit")}
          </Button>
          <Button
            type="button"
            variant="destructiveGhost"
            size="sm"
            disabled={deleting}
            onClick={() => { close(); onRequestDelete(); }}
          >
            <Trash2 className="size-3.5" />
            {t("common.delete")}
          </Button>
        </div>
      )}
    </div>
  );
}
