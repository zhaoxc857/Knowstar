import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Cpu, LoaderCircle, Puzzle, Send, Sparkles, Square, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { MAX_ADDON_SKILLS, type SkillAddonSelectorProps } from "@/components/SkillAddonSelector";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SkillView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export type TutorSkills = Pick<SkillAddonSelectorProps, "scopeKind" | "selectedIds" | "onChange">;

interface ComposerProps {
  field: RefObject<HTMLTextAreaElement | null>;
  input: string;
  onInput: (text: string) => void;
  placeholder: string;
  skills?: TutorSkills;
  smart?: boolean;
  onSmartChange?: (value: boolean) => void;
  onModelCommand?: () => void;
  hasModel: boolean;
  streaming: boolean;
  submitting: boolean;
  onSend: () => void;
  onCancel: () => void;
  saveNote?: ReactNode;
}

interface Command {
  id: string;
  title: string;
  description: string;
  skill?: SkillView;
  checked?: boolean;
}

function slashAtCaret(field: HTMLTextAreaElement) {
  const { value, selectionStart: end, selectionEnd } = field;
  if (selectionEnd !== end || (end < value.length && value[end] !== "\n")) return null;
  const start = value.lastIndexOf("\n", end - 1) + 1;
  const match = /^[ \t]*\/([^/\n]*)$/.exec(value.slice(start, end));
  return match && { start, end, value, query: match[1].trim().toLowerCase() };
}

function localized(field: Record<string, string>, lang: string, fallback = "") {
  return field[lang] || field["en-US"] || field["zh-CN"] || Object.values(field)[0] || fallback;
}

export function TutorComposer({
  field, input, onInput, placeholder, skills, smart, onSmartChange, onModelCommand,
  hasModel, streaming, submitting, onSend, onCancel, saveNote,
}: ComposerProps) {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const composing = useRef(false);
  const restoreCaret = useRef<number | null>(null);
  const menuId = useId();
  const [range, setRange] = useState<ReturnType<typeof slashAtCaret>>(null);
  const [highlight, setHighlight] = useState(0);
  const [enabling, setEnabling] = useState<string | null>(null);
  const [error, setError] = useState("");
  const revision = useRef(0);
  const open = range?.value === input && !!(onModelCommand || onSmartChange || skills);
  const selected = skills?.selectedIds;
  const scope = skills?.scopeKind;
  const list = useQuery({
    queryKey: ["skills"],
    queryFn: async () => {
      const result = await api.skillList();
      return Array.isArray(result) ? result : [];
    },
    enabled: !!skills && (open || !!selected?.length),
    retry: false,
    staleTime: 30_000,
  });
  const candidates = useMemo(() => (list.data ?? []).filter((item) =>
    item.source !== "builtin" && item.source !== "research"
    && (item.stage === "any" || item.stage === "tutor")
    && (!scope || item.scope.includes(scope)),
  ).sort((a, b) => Number(b.enabled) - Number(a.enabled)), [list.data, scope]);

  useEffect(() => {
    if (!list.data || !selected?.length) return;
    const valid = selected.filter((id) => candidates.some((item) => item.id === id && item.enabled));
    if (valid.length !== selected.length) skills?.onChange(valid);
  }, [list.data, candidates, selected, skills]);

  const maxed = (selected?.length ?? 0) >= MAX_ADDON_SKILLS;
  const commands: Command[] = [];
  if (open && range) {
    const matches = (...parts: string[]) => parts.some((part) => part.toLowerCase().includes(range.query));
    if (onModelCommand && matches("model", "模型", t("tutor.slash.model"))) {
      commands.push({ id: "model", title: t("tutor.slash.model"), description: "/model" });
    }
    if (onSmartChange && matches("smart", "智能选 Skill", t("tutor.smartSkillMode"))) {
      commands.push({ id: "smart", title: t("tutor.smartSkillMode"), description: t("tutor.smartSkillHint"), checked: !!smart });
    }
    if (skills) {
      for (const item of candidates) {
        const checked = selected?.includes(item.id);
        if (maxed && !checked) continue;
        if (!matches(item.id, ...Object.values(item.name), ...Object.values(item.description), item.attribution?.category ?? "")) continue;
        commands.push({
          id: "skill:" + item.id,
          title: localized(item.name, i18n.language, item.id),
          description: localized(item.description, i18n.language, item.id),
          checked,
          skill: item,
        });
      }
    }
  }
  const active = Math.min(highlight, commands.length - 1);
  const activeId = active >= 0 ? menuId + "-" + active : undefined;
  useEffect(() => {
    if (activeId) document.getElementById(activeId)?.scrollIntoView?.({ block: "nearest" });
  }, [activeId]);

  function close() {
    revision.current += 1;
    setRange(null);
    setError("");
  }

  useEffect(() => {
    close();
    return () => { revision.current += 1; };
  }, [scope]);

  useLayoutEffect(() => {
    const pos = restoreCaret.current;
    if (pos === null) return;
    restoreCaret.current = null;
    field.current?.focus();
    field.current?.setSelectionRange(pos, pos);
  }, [field, input]);

  function updateRange(el: HTMLTextAreaElement) {
    revision.current += 1;
    setRange(slashAtCaret(el));
    setHighlight(0);
    setError("");
  }

  async function choose(command: Command) {
    if (!range || enabling) return;
    const item = command.skill;
    if (item && skills) {
      if (!item.enabled) {
        const request = revision.current;
        setEnabling(item.id);
        try {
          const enabled = await api.skillToggle(item.id, true);
          qc.setQueryData<SkillView[]>(["skills"], (prev) =>
            prev?.map((s) => s.id === item.id ? enabled ?? { ...s, enabled: true } : s),
          );
          void qc.invalidateQueries({ queryKey: ["skills"] });
        } catch (err) {
          if (request === revision.current) setError(errorText(err));
          return;
        } finally {
          setEnabling(null);
        }
        // An async enable must not replace a newer draft or attach in another scope.
        if (request !== revision.current || field.current?.value !== input) return;
      }
      skills.onChange(command.checked
        ? skills.selectedIds.filter((id) => id !== item.id)
        : [...skills.selectedIds, item.id]);
    } else if (command.id === "smart") {
      onSmartChange?.(!smart);
    }
    if (command.id !== "model") restoreCaret.current = range.start;
    onInput(input.slice(0, range.start) + input.slice(range.end));
    close();
    if (command.id === "model") onModelCommand?.();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (composing.current || event.nativeEvent.isComposing || event.keyCode === 229) {
      if (event.key === "Escape") event.stopPropagation();
      return;
    }
    if (open && event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      const n = commands.length;
      if (n) setHighlight((active + (event.key === "ArrowDown" ? 1 : -1) + n) % n);
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      if (!open) onSend();
      else if (commands[active]) void choose(commands[active]);
    }
  }

  const chip = "inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-lg border border-primary/20 bg-primary/10 px-2 py-1 text-xs font-medium text-primary hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-3.5 [&_svg]:shrink-0";
  return (
    <>
      {(smart || selected?.length || saveNote) ? (
        <div className="mb-2 flex min-w-0 flex-wrap items-center gap-1.5">
          {smart && onSmartChange && (
            <button type="button" className={chip} data-testid="smart-skill-chip"
              aria-label={t("tutor.slash.turnOff")} title={t("tutor.slash.turnOff")} onClick={() => onSmartChange(false)}>
              <Sparkles /> {t("tutor.smartSkillMode")} <X />
            </button>
          )}
          {selected?.map((id) => {
            const item = candidates.find((s) => s.id === id);
            const name = item ? localized(item.name, i18n.language, id) : id;
            const remove = t("tutor.slash.remove", { name });
            return (
              <button key={id} type="button" data-testid={"skill-addon-chip-" + id}
                aria-label={remove} title={remove} className={cn(chip, "max-w-[calc(50%_-_0.25rem)]")}
                onClick={() => skills?.onChange(selected.filter((s) => s !== id))}>
                <Puzzle /><span className="truncate">{name}</span><X />
              </button>
            );
          })}
          {saveNote && <div className="ml-auto">{saveNote}</div>}
        </div>
      ) : null}
      <div className="relative flex min-w-0 items-end gap-2">
        {open && (
          <div
            id={menuId}
            role="listbox"
            aria-label={t("tutor.slash.label")}
            className="bg-background text-foreground absolute bottom-full left-0 z-30 mb-2 max-h-[min(18rem,38vh)] w-full max-w-md overflow-y-auto overscroll-contain rounded-xl border border-border p-1.5 shadow-xl"
            onMouseDown={(e) => e.preventDefault()}
          >
            {commands.map((item, index) => {
              const Icon = item.skill ? Puzzle : item.id === "model" ? Cpu : Sparkles;
              return (
                <button
                  key={item.id}
                  type="button"
                  id={menuId + "-" + index}
                  tabIndex={-1}
                  role="option"
                  aria-selected={active === index}
                  data-testid={item.skill ? "tutor-skill-" + item.skill.id : item.id === "smart" ? "smart-skill-toggle" : "tutor-command-model"}
                  title={item.description}
                  className={cn("flex w-full min-w-0 items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-sm",
                    active === index ? "bg-primary/10 text-primary" : "hover:bg-accent/60")}
                  onMouseMove={() => setHighlight(index)}
                  onClick={() => void choose(item)}
                >
                  <Icon className="size-4 shrink-0" aria-hidden />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium">{item.title}</span>
                    {item.skill && <span className="mt-0.5 block truncate text-xs text-muted-foreground">{item.description}</span>}
                  </span>
                  {item.id === "model" && <code className="text-xs text-muted-foreground">/model</code>}
                  {item.id === "smart" && (
                    <span className="text-xs">{t(smart ? "tutor.slash.on" : "tutor.slash.off")}</span>
                  )}
                  {item.skill && !item.skill.enabled && (
                    enabling === item.skill.id ? <LoaderCircle className="size-4 motion-safe:animate-spin" />
                      : <span className="text-xs text-primary">{t("skills.addons.enableAndSelect")}</span>
                  )}
                  {item.checked && <Check aria-hidden className="size-4 shrink-0 text-primary" />}
                </button>
              );
            })}
            {(error || list.error) ? (
              <p className="break-words px-3 py-2 text-xs text-destructive" role="alert">{error || errorText(list.error)}</p>
            ) : (maxed || list.isFetching || !commands.length) && (
              <p className="px-3 py-2 text-xs text-muted-foreground" role="status">
                {maxed ? t("skills.addons.maxReached", { max: MAX_ADDON_SKILLS })
                  : list.isFetching ? t("common.loading") : t("tutor.slash.noMatches")}
              </p>
            )}
          </div>
        )}
        <Textarea
          ref={field}
          rows={2}
          className="min-w-0 flex-1 leading-relaxed"
          title={t("tutor.inputHint")}
          aria-label={placeholder}
          aria-controls={open ? menuId : undefined}
          aria-activedescendant={activeId}
          value={input}
          disabled={!hasModel && !onModelCommand}
          placeholder={placeholder + "  " + t("tutor.slash.hint")}
          onChange={(e) => {
            onInput(e.currentTarget.value);
            if (!composing.current) updateRange(e.currentTarget);
          }}
          onCompositionStart={() => { composing.current = true; }}
          onCompositionEnd={(e) => { composing.current = false; updateRange(e.currentTarget); }}
          onBlur={close}
          onSelect={(e) => {
            if (open && range && (e.currentTarget.selectionStart !== range.end || e.currentTarget.selectionEnd !== range.end)) close();
          }}
          onKeyDown={handleKeyDown}
        />
        {streaming ? (
          <Button type="button" variant="destructive" data-testid="tutor-stop-btn" onClick={onCancel}>
            <Square /> {t("common.stop")}
          </Button>
        ) : (
          <Button type="button" data-testid="tutor-send-btn"
            disabled={open || !hasModel || !input.trim() || submitting} onClick={onSend}>
            <Send /> {t("common.send")}
          </Button>
        )}
      </div>
    </>
  );
}
