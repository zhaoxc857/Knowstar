import { useEffect, useId, useRef, useState } from "react";
import { Check, ChevronUp, RotateCcw, Search, Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { canUseChatGptPlan, chatGptLabel } from "@/lib/chatGpt";
import { isProviderReady, type ModelRef, type ProviderView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface PickerProps {
  providers: ProviderView[];
  loading: boolean;
  pinned: boolean;
  model?: string | null;
  providerId?: string;
  open: boolean;
  disabled: boolean;
  onOpen: () => void;
  onClose: (focusInput?: boolean) => void;
  onChange: (ref: ModelRef | null) => void;
  onSettings?: () => void;
}

function choicesFor(provider: ProviderView) {
  const chat = provider.kind === "chatgpt";
  if (chat ? !canUseChatGptPlan(provider) : !isProviderReady(provider)) return [];
  const source = chat ? chatGptLabel(provider) : provider.name;
  return provider.models.map(({ id, displayName }) => ({
    ref: { providerId: provider.id, model: id },
    name: displayName || id,
    source,
  }));
}

export function TutorModelPicker(props: PickerProps) {
  const { t } = useTranslation();
  const { providers, providerId, model, onClose, onChange, open } = props;
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listId = useId();
  const current = providers.find((p) => p.id === providerId);
  const label = current?.models.find((m) => m.id === model)?.displayName || model;
  // A local and a hosted endpoint can expose exactly the same model ID.
  const ambiguous = current && label && providers.some((p) =>
    p.id !== current.id && p.models.some((m) => (m.displayName || m.id) === label),
  );
  const triggerLabel = ambiguous ? current.name + " · " + label : label;
  const needle = query.trim().toLowerCase();
  const options = open ? providers.flatMap(choicesFor).filter(({ ref, name, source }) =>
    [ref.model, name, source].some((part) => part.toLowerCase().includes(needle)),
  ) : [];
  const active = Math.min(index, options.length - 1);

  useEffect(() => {
    if (!open) {
      setIndex(0);
      setQuery("");
      return;
    }
    search.current?.focus();
    function dismiss(event: Event) {
      if (!root.current?.contains(event.target as Node)) onClose();
    }
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("focusin", dismiss);
    return () => {
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("focusin", dismiss);
    };
  }, [open, onClose]);

  useEffect(() => {
    if (open && active >= 0) {
      document.getElementById(listId + active)?.scrollIntoView?.({ block: "nearest" });
    }
  }, [open, active, listId, needle]);

  function choose(ref: ModelRef | null) {
    onChange(ref);
    onClose(true);
  }

  return (
    <div ref={root} className="min-w-0 max-w-full">
      <button
        type="button"
        data-testid="tutor-model-trigger"
        className={cn(
          "inline-flex max-w-full items-center gap-1 rounded-lg px-1.5 py-1.5 text-[13px] font-medium text-foreground/80 hover:bg-foreground/6 hover:text-foreground",
          (props.pinned || open) && "bg-foreground/6 text-foreground",
        )}
        title={[current?.name, label, "/model"].filter(Boolean).join(" · ")}
        aria-label={t("tutorModels.switch") + (triggerLabel ? " · " + triggerLabel : "")}
        aria-haspopup="dialog"
        aria-expanded={open}
        disabled={props.disabled}
        onClick={() => {
          if (open) return onClose(true);
          props.onOpen();
        }}
      >
        <span className="truncate">{triggerLabel || t("tutorModels.switch")}</span>
        <ChevronUp className={cn("size-3.5 shrink-0 opacity-70", open && "rotate-180")} />
      </button>
      {open && (
        <div
          role="dialog"
          aria-label={t("tutorModels.switch")}
          className="absolute bottom-full left-0 z-40 mb-1.5 flex max-h-[var(--ks-menu-room,100vh)] w-full max-w-sm flex-col overflow-y-auto overscroll-contain rounded-2xl border border-border/80 bg-background p-1.5 text-foreground shadow-xl"
          onKeyDown={(e) => {
            if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
            e.preventDefault();
            e.stopPropagation();
            onClose(true);
          }}
        >
          <div className="flex items-center gap-2 border-b border-border/60 px-2 py-2">
            <Search className="size-4 shrink-0 text-muted-foreground" />
            <input
              ref={search}
              role="combobox"
              aria-expanded
              aria-controls={listId}
              aria-activedescendant={active >= 0 ? listId + active : undefined}
              aria-label={t("tutorModels.search")}
              placeholder={t("tutorModels.search")}
              className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground"
              value={query}
              onChange={(e) => { setQuery(e.target.value); setIndex(0); }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229 || !options.length) return;
                if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                  e.preventDefault();
                  setIndex((active + (e.key === "ArrowDown" ? 1 : -1) + options.length) % options.length);
                } else if (e.key === "Enter") {
                  e.preventDefault();
                  choose(options[active].ref);
                }
              }}
            />
            <kbd className="text-[11px] text-muted-foreground">/model</kbd>
          </div>
          <div id={listId} role="listbox" aria-label={t("tutorModels.switch")} className="my-1 min-h-12 max-h-[min(29vh,16rem)] overflow-y-auto overscroll-contain empty:hidden">
            {options.map(({ ref, name, source }, i) => {
              const selected = providerId === ref.providerId && model === ref.model;
              return (
                <button
                  type="button"
                  key={JSON.stringify(ref)}
                  role="option"
                  aria-selected={selected}
                  id={listId + i}
                  tabIndex={-1}
                  title={source + " · " + ref.model}
                  className={cn("flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left hover:bg-muted", active === i && "bg-primary/10")}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => choose(ref)}
                >
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-medium">{name}</span>
                    <span className="block truncate text-xs text-muted-foreground">{source}</span>
                  </span>
                  {selected && <Check className="size-4 shrink-0 text-primary" />}
                </button>
              );
            })}
          </div>
          {!options.length && (
            <p className="ks-hint px-2 py-3">{t(props.loading ? "common.loading" : needle ? "tutorModels.notFound" : "tutorModels.empty")}</p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 px-2 pt-2 pb-1 text-xs text-muted-foreground">
            {props.pinned ? (
              <button type="button" className="inline-flex items-center gap-1 hover:text-primary" onClick={() => choose(null)}>
                <RotateCcw className="size-3.5" />{t("tutorModels.follow")}
              </button>
            ) : <span>{t("tutorModels.scope")}</span>}
            <Link to="/settings?tab=models" className="inline-flex items-center gap-1 hover:text-primary" onClick={() => { onClose(); props.onSettings?.(); }}>
              <Settings2 className="size-3.5" />{t("tutorModels.manage")}
            </Link>
          </div>
        </div>
      )}
    </div>
  );
}
