import { StudyLabel } from "@/components/StudyLabel";
import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowUpRight, Search, X } from "lucide-react";
import { api } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import { Button } from "@/components/ui/button";
import { SpecializedAgentModal, type SpecializedAgentModalProps } from "./SpecializedAgentModal";

type CoachProps = Omit<SpecializedAgentModalProps, "isOpen"> & { materialId?: string | null };
type Target = { id: string; title: string; detail?: string | null };

async function loadTargets(topic: boolean, kind?: string | null, id?: string | null): Promise<Target[]> {
  if (kind && kind !== "global" && !id) return [];
  const scope = kind === "course" ? { courseId: id }
    : kind === "material" ? { materialId: id }
    : kind === "plan" ? { planId: id }
    : kind === "kp" ? { kpId: id } : {};
  if (kind && !["course", "material", "plan", "kp", "global"].includes(kind)) return [];
  if (topic) {
    const points = kind === "plan" ? (await api.knowledgeGraphGet(scope)).nodes
      : await api.knowledgePointsList(scope);
    return points.map(point => ({ id: point.id, title: point.title, detail: point.summary }));
  }
  return (await api.mistakesList(scope))
    .filter(mistake => mistake.status !== "resolved")
    .map(mistake => ({ id: mistake.id, title: mistake.stem || mistake.kpTitle || mistake.errorType, detail: mistake.kpTitle }));
}

// Freeze the scope, excerpt and explicitly chosen model at launch. A reader scroll
// or a background settings refresh must never start a second paid opening.
export function TutorCoach(props: CoachProps) {
  const [initial] = useState(props);
  const { agentId, materialId, ...launch } = initial;
  const useMaterial = initial.scopeKind === "artifact" && !!materialId;
  const scopeKind = useMaterial ? "material" : initial.scopeKind;
  const scopeId = useMaterial ? materialId : initial.scopeId;
  const [target, setTarget] = useState<Target | null>(null);
  const topic = agentId === "feynman-examiner";
  const kpId = initial.kpId || (scopeKind === "kp" ? scopeId : null);
  const mistakeId = initial.mistakeId || (scopeKind === "mistake" ? scopeId : null);
  const needsTarget = topic ? !kpId && !initial.defenseMode && !initial.transferContext
    : agentId === "misconception-diagnostician" && !mistakeId;
  if (needsTarget && !target) {
    return <CoachTargetPicker topic={topic} scopeKind={scopeKind} scopeId={scopeId}
      title={initial.title} onSelect={setTarget} onClose={props.onClose} />;
  }
  const narrow = !!target && (!scopeKind || scopeKind === "global");
  return createPortal(
    <SpecializedAgentModal {...launch} agentId={agentId} isOpen onClose={props.onClose}
      title={target?.title ?? initial.title}
      scopeKind={narrow ? (topic ? "kp" : "mistake") : scopeKind}
      scopeId={narrow ? target.id : scopeId}
      kpId={topic && target ? target.id : kpId}
      mistakeId={!topic && target ? target.id : mistakeId}
      resumeExisting={!!target || !!kpId || !!mistakeId || !!initial.selectedText}
    />, document.body,
  );
}

function CoachTargetPicker({ topic, scopeKind, scopeId, title, onSelect, onClose }: {
  topic: boolean;
  scopeKind?: string | null;
  scopeId?: string | null;
  title?: string | null;
  onSelect: (target: Target) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const titleId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const results = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const targets = useQuery({
    queryKey: ["tutorCoachTargets", topic, scopeKind, scopeId],
    queryFn: () => loadTargets(topic, scopeKind, scopeId),
    retry: false,
    gcTime: 0,
  });
  const needle = query.trim().toLowerCase();
  const options = targets.data?.filter(item => !needle ||
    [item.title, item.detail].some(text => text?.toLowerCase().includes(needle))) ?? [];
  // Close while the dialog is still connected so the browser restores focus
  // before the coach captures the element to return to.
  useLayoutEffect(() => {
    const el = dialog.current;
    el?.showModal?.();
    el?.querySelector("input")?.focus();
    return () => el?.close?.();
  }, []);
  return createPortal(
    <dialog ref={dialog} open={typeof HTMLDialogElement.prototype.showModal !== "function"}
      onCancel={onClose} aria-labelledby={titleId} data-testid="coach-target-picker"
      onKeyDown={event => {
        if (event.nativeEvent.isComposing || event.keyCode === 229 || event.shiftKey ||
          event.ctrlKey || event.altKey || event.metaKey) return;
        const search = event.currentTarget.querySelector("input");
        const inSearch = event.target === search;
        if (inSearch && event.key === "Enter" && options.length === 1) {
          // Focus moves immediately. Don't let this Enter type in the new textarea.
          event.preventDefault();
          onSelect(options[0]);
          return;
        }
        if (!results.current || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
        const buttons = Array.from(results.current.querySelectorAll("button"));
        const index = buttons.findIndex(button => button === event.target);
        if (!inSearch && index === -1) return;
        event.preventDefault();
        const down = event.key === "ArrowDown";
        const next = inSearch ? (down ? 0 : buttons.length - 1) : index + (down ? 1 : -1);
        (buttons[next] ?? search)?.focus();
      }}
      className="m-auto w-[min(28rem,92vw)] max-w-none rounded-2xl border bg-background p-4 text-foreground shadow-xl backdrop:bg-black/30">
      <div className="flex items-center gap-2">
        <h2 id={titleId} className="flex-1 font-semibold">
          {t(topic ? "playground.coaches.chooseTopic" : "playground.coaches.chooseMistake")}
        </h2>
        <Button variant="ghost" size="icon" className="size-7" aria-label={t("common.close")} onClick={onClose}><X /></Button>
      </div>
      <p className="mt-1 truncate text-xs text-muted-foreground"><StudyLabel text={title || t("playground.scopes.global")} /></p>
      <label className="my-3 flex items-center gap-2 rounded-lg border px-3 py-2 focus-within:ring-2 focus-within:ring-ring">
        <Search className="size-4 text-muted-foreground" />
        <input type="search" value={query} onChange={e => setQuery(e.target.value)}
          className="min-w-0 flex-1 bg-transparent text-sm outline-none" placeholder={t("playground.coaches.search")}
          aria-label={t("playground.coaches.search")} />
      </label>
      {targets.isPending ? <p className="text-sm" role="status">{t("common.loading")}</p>
        : targets.isError ? <div role="alert" className="text-sm text-destructive">
          {errorText(targets.error)}
          <Button size="sm" variant="ghost" onClick={() => void targets.refetch()}>{t("common.retry")}</Button>
        </div>
        : !options.length ? <p className="py-2 text-sm text-muted-foreground" role="status">
          {t(needle ? "playground.coaches.noMatch" : topic ? "playground.coaches.noTopic" : "playground.coaches.noMistake")}
        </p> : (
          <div ref={results} className="max-h-[48vh] overflow-y-auto overscroll-contain">
            {options.map(item => (
              <button type="button" key={item.id} onClick={() => onSelect(item)}
                className="flex w-full items-center gap-2 rounded-lg p-2.5 text-left hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
                <span className="min-w-0 flex-1">
                  <span className="line-clamp-2 break-words text-sm font-medium"><StudyLabel text={item.title} /></span>
                  {item.detail && <span className="mt-1 block truncate text-xs text-muted-foreground"><StudyLabel text={item.detail} /></span>}
                </span>
                <ArrowUpRight className="size-4 shrink-0 text-muted-foreground" />
              </button>
            ))}
          </div>
        )}
    </dialog>, document.body,
  );
}
