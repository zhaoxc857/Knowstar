import { ArrowUp, ListChecks, ListTree, NotebookPen } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ArtifactSummary } from "@/lib/ipc";
import { DocRenderer, type DocRendererProps } from "./DocRenderer";
import { DocExcerpt } from "./DocExcerpt";
import { Button, buttonVariants } from "./ui/button";

interface Destination {
  element: HTMLElement;
  label: string;
  math?: boolean;
  question?: number;
}

// Read the rendered top level once. Markdown in a quote, code sample, exercise or
// answer does not belong in the outline. KaTeX embeds two versions of each formula.
function destinations(root: HTMLElement) {
  const items: Destination[] = [];
  let count = 0;
  for (const element of root.querySelectorAll<HTMLElement>(
    ":scope > .ks-prose > :is(h1, h2, h3, [data-study-question])",
  )) {
    if (element.hasAttribute("data-study-question")) {
      items.push({ element, label: "", question: ++count });
      continue;
    }
    const copy = element.cloneNode(true) as HTMLElement;
    copy.querySelectorAll("button, [role=tooltip]").forEach(node => node.remove());
    const formulas = copy.querySelectorAll(".katex");
    for (const formula of formulas) {
      // textContent flattens scripts and contains both MathML and the visual copy.
      const tex = formula.querySelector("annotation")?.textContent;
      if (tex) formula.replaceWith("$" + tex + "$");
      else formula.querySelector(".katex-mathml")?.remove();
    }
    const label = copy.textContent?.trim().replace(/\s+/g, " ");
    if (label) items.push({ element, label, math: formulas.length > 0 });
  }
  return items;
}

// Store only artifact IDs and checked bits, never course content or answers.
// Artifacts are immutable. A regenerated edition has its own ID.
const checklistKey = "knowstar.study.checklists.v1";
function readChecklists(): Map<string, string> {
  try {
    return new Map(JSON.parse(localStorage.getItem(checklistKey) ?? "[]"));
  } catch {
    return new Map();
  }
}

function saveChecklist(id: string, boxes: HTMLInputElement[]) {
  const records = readChecklists();
  records.delete(id);
  if (boxes.some(box => box.checked !== box.defaultChecked)) {
    records.set(id, boxes.map(box => box.checked ? "1" : "0").join(""));
  }
  try {
    localStorage.setItem(checklistKey, JSON.stringify([...records].slice(-100)));
  } catch {
    // Local storage can be disabled. Continue tracking in the open document.
  }
}

type StudyProps = DocRendererProps & { documentId: string };
export function StudyDocument(props: StudyProps | (DocRendererProps & { summary: ArtifactSummary })) {
  // Remount on a document switch so drafts, revealed answers and navigation stay local.
  if ("summary" in props) {
    const { summary: { id, courseId, materialId, planId, title }, ...body } = props;
    return <DocumentBody key={id} documentId={id} enableSelectionMenu
      selectionContext={{ artifactId: id, courseId, materialId, planId, label: title }} {...body} />;
  }
  return <DocumentBody key={props.documentId} {...props} />;
}

function DocumentBody({ documentId, ...props }: StudyProps) {
  const { t } = useTranslation();
  const root = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDetailsElement>(null);
  const [items, setItems] = useState<Destination[]>([]);
  const [next, setNext] = useState(0);
  const [tasks, setTasks] = useState<HTMLInputElement[]>([]);
  const [done, setDone] = useState(0);
  useLayoutEffect(() => {
    setItems(root.current ? destinations(root.current) : []);
    setNext(0);
    const boxes = Array.from(root.current?.querySelectorAll<HTMLInputElement>("input[data-study-task]") ?? []);
    const saved = boxes.length ? readChecklists().get(documentId) : undefined;
    const bits = typeof saved === "string" && saved.length === boxes.length && /^[01]+$/.test(saved) ? saved : null;
    boxes.forEach((box, index) => {
      const label = box.closest("li")?.cloneNode(true) as HTMLElement | undefined;
      label?.querySelectorAll("ol, ul, button, .katex-mathml").forEach(child => child.remove());
      box.setAttribute("aria-label", label?.textContent?.trim() || String(index + 1));
      box.checked = bits ? bits[index] === "1" : box.defaultChecked;
    });
    setTasks(boxes);
    setDone(boxes.filter(box => box.checked).length);
  }, [props.content, documentId]);

  const questions = items.filter(item => item.question);
  const jump = (item?: Destination) => {
    if (menu.current) menu.current.open = false;
    const target = item?.element ?? root.current?.querySelector<HTMLElement>(".ks-prose > h1:first-child") ?? root.current;
    if (!target) return;
    target.tabIndex = -1;
    target.focus({ preventScroll: true });
    target.scrollIntoView?.({ block: "start" });
    if (item?.question) setNext(item.question % questions.length);
    else if (!item) setNext(0);
  };
  const jumpTask = () => {
    if (menu.current) menu.current.open = false;
    const task = tasks.find(box => !box.checked) ?? tasks[0];
    task?.focus({ preventScroll: true });
    task?.scrollIntoView?.({ block: "center" });
  };
  const top = t("artifacts.top");

  return (
    <div className="ks-study-document @container/study mx-auto min-w-0 max-w-[52rem]">
      {(items.length > 1 || questions.length > 0 || tasks.length > 0) && (
        <nav aria-label={t("artifacts.navigation")}
          className="sticky top-0 z-20 mb-4 flex min-w-0 items-center gap-2 border-b border-border bg-background/95 py-2 backdrop-blur-md">
          {items.length > 1 && (
            <details ref={menu} className="min-w-0"
              onBlur={event => {
                if (!event.currentTarget.contains(event.relatedTarget)) event.currentTarget.open = false;
              }}
              onKeyDown={event => {
                if (event.key !== "Escape" || !event.currentTarget.open) return;
                event.preventDefault();
                event.stopPropagation();
                event.currentTarget.open = false;
                event.currentTarget.querySelector("summary")?.focus();
              }}>
              <summary title={t("artifacts.outline")} className={buttonVariants({ variant: "ghost", size: "sm", className: "cursor-pointer list-none" })}>
                <ListTree aria-hidden /><span className="@max-[420px]/study:sr-only">{t("artifacts.outline")}</span>
              </summary>
              <div className="ks-glass-dense absolute top-full left-0 max-h-[45vh] w-full max-w-md overflow-y-auto rounded-xl border p-1 shadow-md">
                {items.map(({ element, question, label, math }, index) => (
                  <button type="button" key={index} onClick={() => jump(items[index])}
                    className="block w-full rounded-lg px-3 py-2 text-left text-sm hover:bg-muted focus-visible:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring [overflow-wrap:anywhere]">
                    <span className={element.tagName === "H3" ? "block pl-3 text-muted-foreground" : undefined}>
                      {question ? t("artifacts.exercise", { number: question }) : math ? <DocExcerpt text={label} /> : label}
                    </span>
                  </button>
                ))}
              </div>
            </details>
          )}
          <div className="ml-auto flex items-center gap-1">
            {tasks.length > 0 && (
              <Button type="button" variant="ghost" size="sm" onClick={jumpTask}
                className="px-2 text-muted-foreground" title={t("artifacts.checklistHint")}
                aria-label={t("artifacts.checklist", { done, total: tasks.length })}>
                <ListChecks aria-hidden /><span className="tabular-nums">{done}/{tasks.length}</span>
              </Button>
            )}
            {questions.length > 0 && (
              <Button type="button" size="sm" variant="subtle" title={t("artifacts.jumpExercise")}
                onClick={() => jump(questions[next])}>
                <NotebookPen aria-hidden /><span className="@max-[420px]/study:sr-only">{t("artifacts.jumpExercise")}</span>
                {questions.length > 1 && <span className="tabular-nums">{next + 1}</span>}
              </Button>
            )}
            <Button type="button" size="icon" className="size-8" variant="ghost" aria-label={top}
              title={top} onClick={() => jump()}><ArrowUp aria-hidden /></Button>
          </div>
        </nav>
      )}
      <div ref={root} className="ks-study-body min-w-0" onChange={event => {
        if (!(event.target instanceof HTMLInputElement) || !tasks.includes(event.target)) return;
        setDone(tasks.filter(task => task.checked).length);
        saveChecklist(documentId, tasks);
      }}>
        <DocRenderer {...props} interactiveTasks />
      </div>
    </div>
  );
}
