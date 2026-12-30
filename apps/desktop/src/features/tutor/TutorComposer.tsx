import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { MathInputPreview } from "@/components/DocExcerpt";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowUp, Check, Cpu, ListPlus, LoaderCircle, Plus, Puzzle, Sparkles, Square, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { MAX_ADDON_SKILLS, type SkillAddonSelectorProps } from "@/components/SkillAddonSelector";
import { useErrorText } from "@/lib/errors";
import { api, type SkillView, type TutorMessage } from "@/lib/ipc";
import type { LearningAgentId } from "@/lib/agentIpc";
import { cn } from "@/lib/utils";
import { COACH_LAUNCHERS, STUDY_SKILLS, studyPrefix } from "./tutorCommands";
import { localizedSkillText, useSkillCatalog } from "@/features/skills/useSkillCatalog";

export type TutorSkills = Pick<SkillAddonSelectorProps, "scopeKind" | "selectedIds" | "onChange">;

interface ComposerProps {
  field: RefObject<HTMLTextAreaElement | null>;
  input: string;
  history?: readonly TutorMessage[];
  onInput: (text: string) => void;
  placeholder: string;
  skills?: TutorSkills;
  smart?: boolean;
  onSmartChange?: (value: boolean) => void;
  onModelCommand?: () => void;
  onCoach?: (id: LearningAgentId) => void;
  hasModel: boolean;
  streaming: boolean;
  canQueue?: boolean;
  submitting: boolean;
  onSend: () => void;
  onCancel: () => void;
  saveNote?: ReactNode;
  modelPicker?: ReactNode;
}

interface Command {
  id: string;
  title: string;
  description: string;
  skill?: SkillView;
  study?: boolean;
  coach?: LearningAgentId;
  icon?: typeof Sparkles;
  checked?: boolean;
}

function slashAtCaret(field: HTMLTextAreaElement) {
  const { value, selectionStart: end, selectionEnd } = field;
  if (selectionEnd !== end || (end < value.length && value[end] !== "\n")) return null;
  const start = value.lastIndexOf("\n", end - 1) + 1;
  const match = /^[ \t]*\/([^/\n]*)$/.exec(value.slice(start, end));
  if (match && /\s/.test(match[1]) && studyPrefix(value.slice(start, end))) return null;
  return match && { start, end, value, query: match[1].trim().toLowerCase() };
}

export function TutorComposer({
  field, input, history, onInput, placeholder, skills, smart, onSmartChange, onModelCommand, onCoach,
  hasModel, streaming, canQueue, submitting, onSend, onCancel, saveNote, modelPicker,
}: ComposerProps) {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const composing = useRef(false);
  const restoreCaret = useRef<number | null>(null);
  const historyCursor = useRef<string | null>(null);
  const menuId = useId();
  const [range, setRange] = useState<ReturnType<typeof slashAtCaret>>(null);
  const [highlight, setHighlight] = useState(0);
  const [enabling, setEnabling] = useState<string | null>(null);
  const [error, setError] = useState("");
  const revision = useRef(0);
  const hasCommands = !!(onModelCommand || onSmartChange || skills || onCoach);
  const study = studyPrefix(input);
  const open = range?.value === input && hasCommands;
  const selected = skills?.selectedIds;
  const scope = skills?.scopeKind;
  const list = useSkillCatalog(!!skills && (open || !!selected?.length));
  const candidates = useMemo(() => (list.data ?? []).filter((item) =>
    item.source !== "builtin"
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
    for (const { id, icon } of STUDY_SKILLS) {
      const title = t("tutor.study." + id + ".title");
      const description = t("tutor.study." + id + ".hint");
      if (matches(id, title, description)) commands.push({ id, title, description, icon, study: true });
    }
    if (onCoach) {
      for (const { id, command, titleKey, hintKey, icon } of COACH_LAUNCHERS) {
        const title = t(titleKey);
        const description = t(hintKey);
        if (matches(command, id, title, description)) {
          commands.push({ id: command, title, description, icon, coach: id });
        }
      }
    }
    if (skills) {
      for (const item of candidates) {
        const checked = selected?.includes(item.id);
        if (maxed && !checked) continue;
        if (!matches(item.id, ...Object.values(item.name), ...Object.values(item.description), item.attribution?.category ?? "")) continue;
        commands.push({
          id: "skill:" + item.id,
          title: localizedSkillText(item.name, i18n.language, item.id),
          description: localizedSkillText(item.description, i18n.language, item.id),
          checked,
          skill: item,
        });
      }
    }
  }
  if (range?.query) {
    const priority = (c: Command) => c.id === range.query ? 0 : c.id.startsWith(range.query) ? 1 : 2;
    commands.sort((a, b) => priority(a) - priority(b));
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

  function toggleCommands() {
    if (open) return close();
    const el = field.current;
    if (!el) return;
    el.focus({ preventScroll: true });
    // A zero-length range opens commands without inserting a slash or
    // replacing selected text. Typed slash commands always have a length.
    revision.current += 1;
    setRange({ value: input, start: el.selectionEnd, end: el.selectionEnd, query: "" });
    setHighlight(0);
    setError("");
  }

  async function choose(command: Command) {
    if (!range || enabling) return;
    if (command.study) {
      const rest = input.slice(0, range.start) + input.slice(range.end);
      const body = rest.slice(studyPrefix(rest)?.length ?? 0);
      const value = "/" + command.id + " " + body;
      restoreCaret.current = value.length;
      onInput(value);
      close();
      return;
    }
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
    if (range.start !== range.end) {
      if (command.id !== "model") restoreCaret.current = range.start;
      onInput(input.slice(0, range.start) + input.slice(range.end));
    }
    close();
    if (command.id === "model") onModelCommand?.();
    if (command.coach) onCoach?.(command.coach);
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
    if (streaming && event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) onCancel();
      return;
    }
    if (open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      const n = commands.length;
      if (n) setHighlight((active + (event.key === "ArrowDown" ? 1 : -1) + n) % n);
      return;
    }
    // Browse text only. A new question keeps the current excerpt, model and skills.
    if (!open && history?.length && (event.key === "ArrowUp" || event.key === "ArrowDown")
      && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
      const field = event.currentTarget;
      if (field.selectionStart !== input.length || field.selectionEnd !== input.length) return;
      const questions = history.filter(turn => turn.role === "user" && turn.content.trim());
      const current = !input ? questions.length
        : questions.findIndex(turn => turn.id === historyCursor.current && turn.content === input);
      if (current < 0 || (!input && event.key === "ArrowDown") || !questions.length) return;
      event.preventDefault();
      const next = questions[Math.max(0, current + (event.key === "ArrowUp" ? -1 : 1))];
      historyCursor.current = next?.id ?? null;
      if (next?.content !== input) restoreCaret.current = next?.content.length ?? 0;
      onInput(next?.content ?? "");
      return;
    }
    if (open && event.key === "Tab" && !event.shiftKey && commands[active]?.study) {
      event.preventDefault();
      void choose(commands[active]);
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      if (!open && (!streaming || canQueue)) onSend();
      else if (commands[active]) void choose(commands[active]);
    }
  }

  const chip = "inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-lg bg-foreground/6 px-2 py-1 text-xs font-medium text-foreground/80 hover:bg-foreground/10 focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-3.5 [&_svg]:shrink-0";
  const sendButton = "inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-foreground text-background transition-colors hover:bg-foreground/85 focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:bg-foreground/15 disabled:text-foreground/55";
  return (
    <div className="ks-composer ks-tutor-input relative min-w-0 rounded-[20px] border px-2.5 pb-2 pt-3">
      {(study || smart || selected?.length) ? (
        <div className="mb-2 flex max-h-20 min-w-0 flex-wrap items-center gap-1.5 overflow-y-auto px-1">
          {study && (
            <button type="button" className={chip} data-testid="tutor-study-remove"
              aria-label={t("tutor.slash.remove", { name: "/" + study.skill.id })}
              title={t("tutor.study." + study.skill.id + ".hint")}
              onClick={() => {
                restoreCaret.current = Math.max(0, input.length - study.length);
                onInput(input.slice(study.length));
                close();
              }}>
              <study.skill.icon />{t("tutor.study." + study.skill.id + ".title")}<X />
            </button>
          )}
          {!study && smart && onSmartChange && (
            <button type="button" className={chip} data-testid="smart-skill-chip"
              aria-label={t("tutor.slash.turnOff")} title={t("tutor.slash.turnOff")} onClick={() => onSmartChange(false)}>
              <Sparkles /> {t("tutor.smartSkillMode")} <X />
            </button>
          )}
          {selected?.map((id) => {
            const item = candidates.find((s) => s.id === id);
            const name = item ? localizedSkillText(item.name, i18n.language, id) : id;
            const remove = t("tutor.slash.remove", { name });
            return (
              <button key={id} type="button" data-testid={"skill-addon-chip-" + id}
                aria-label={remove} title={remove} className={cn(chip, "max-w-[calc(50%_-_0.25rem)]")}
                onClick={() => skills?.onChange(selected.filter((s) => s !== id))}>
                <Puzzle /><span className="truncate">{name}</span><X />
              </button>
            );
          })}
        </div>
      ) : null}
      <div className="min-w-0">
        {open && (
          <div
            id={menuId}
            role="listbox"
            aria-label={t("tutor.slash.label")}
            className="bg-background text-foreground absolute bottom-full left-0 z-30 mb-2 max-h-[min(25rem,56vh,var(--ks-menu-room,100vh))] w-full max-w-md overflow-y-auto overscroll-contain rounded-xl border border-border p-1.5 shadow-xl"
            onMouseDown={(e) => e.preventDefault()}
          >
            {commands.map((item, index) => {
              const Icon = item.icon ?? (item.skill ? Puzzle : item.id === "model" ? Cpu : Sparkles);
              const previous = commands[index - 1];
              const newGroup = !range?.query && previous && ((item.study && !previous.study)
                || (item.coach && !previous.coach) || (item.skill && !previous.skill));
              return (
                <button
                  key={item.id}
                  type="button"
                  id={menuId + "-" + index}
                  tabIndex={-1}
                  role="option"
                  aria-selected={active === index}
                  data-testid={item.skill ? "tutor-skill-" + item.skill.id : item.id === "smart" ? "smart-skill-toggle" : "tutor-command-" + item.id}
                  title={item.description}
                  aria-description={item.description}
                  className={cn("flex w-full min-w-0 items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-sm",
                    newGroup && "mt-1.5",
                    active === index ? "bg-primary/10 text-primary" : "hover:bg-accent/60")}
                  onMouseMove={() => setHighlight(index)}
                  onClick={() => void choose(item)}
                >
                  <Icon className="size-4 shrink-0" aria-hidden />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium">{item.title}</span>
                    {(item.skill || (range?.query && (item.study || item.coach))) &&
                      <span className="mt-0.5 block truncate text-xs text-muted-foreground">{item.description}</span>}
                  </span>
                  {item.id === "smart" && (
                    <span className="text-xs">{t(smart ? "tutor.slash.on" : "tutor.slash.off")}</span>
                  )}
                  {!item.skill && <code className="text-xs text-muted-foreground">/{item.id}</code>}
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
        <textarea
          ref={field}
          rows={2}
          className="block max-h-[min(13rem,28vh)] min-h-[2.8rem] w-full resize-none bg-transparent px-1.5 text-sm leading-[1.55] outline-none placeholder:text-muted-foreground [field-sizing:content]"
          title={t("tutor.inputHint")}
          aria-label={placeholder}
          aria-controls={open ? menuId : undefined}
          aria-activedescendant={activeId}
          value={input}
          disabled={!hasModel && !onModelCommand}
          placeholder={streaming && canQueue && !input ? t("tutor.queue.placeholder") : placeholder}
          onChange={(e) => {
            historyCursor.current = null;
            onInput(e.currentTarget.value);
            if (!composing.current) updateRange(e.currentTarget);
          }}
          onCompositionStart={() => { composing.current = true; }}
          onCompositionEnd={(e) => { composing.current = false; updateRange(e.currentTarget); }}
          onBlur={close}
          onSelect={(e) => {
            if (open && range && range.start !== range.end &&
              (e.currentTarget.selectionStart !== range.end || e.currentTarget.selectionEnd !== range.end)) close();
          }}
          onKeyDown={handleKeyDown}
        />
      </div>
      <MathInputPreview text={input} />
      <div className="mt-2 flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
        {hasCommands && (
          <button type="button" data-testid="tutor-commands-btn" aria-label={t("tutor.slash.label")}
            aria-haspopup="listbox" aria-expanded={open} aria-controls={open ? menuId : undefined}
            title={t("tutor.slash.hint")} onMouseDown={e => e.preventDefault()} onClick={toggleCommands}
            className={cn("inline-flex size-8 shrink-0 items-center justify-center rounded-full text-foreground/80 hover:bg-foreground/8", open && "bg-foreground/10")}>
            <Plus className={cn("size-[19px] motion-safe:transition-transform", open && "rotate-45")} />
          </button>
        )}
        {modelPicker}
        <div className="ml-auto shrink-0">{saveNote}</div>
        {streaming && canQueue && input.trim() && (
          <button type="button" data-testid="tutor-enqueue" className="inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-primary/10 text-primary hover:bg-primary/20"
            aria-label={t("tutor.queue.add")} title={t("tutor.queue.add") + " (Enter)"}
            disabled={open || !hasModel} onClick={onSend}>
            <ListPlus className="size-4" />
          </button>
        )}
        {streaming ? (
          <button type="button" className={sendButton} data-testid="tutor-stop-btn" onClick={onCancel}
            aria-label={t("common.stop")} title={t("common.stop") + " (Esc)"}>
            <Square className="size-3.5 fill-current" />
          </button>
        ) : (
          <button type="button" className={sendButton} data-testid="tutor-send-btn"
            aria-label={t("common.send")} title={t("common.send") + " (Enter)"}
            disabled={open || !hasModel || !input.trim() || submitting} onClick={onSend}>
            <ArrowUp className="size-[19px]" strokeWidth={2.3} />
          </button>
        )}
      </div>
    </div>
  );
}
