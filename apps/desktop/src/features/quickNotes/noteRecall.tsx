import { createContext, useContext, useState, type ReactNode } from "react";
import { EyeOff, RotateCcw } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Components, ExtraProps } from "react-markdown";
import type rehypeKatex from "rehype-katex";
import { cn } from "@/lib/utils";

type Element = NonNullable<ExtraProps["node"]>;
type Child = Element["children"][number];
type Transform = ReturnType<typeof rehypeKatex>;

function hasControl(node: Child): boolean {
  return node.type === "element" &&
    (["a", "img", "button", "input"].includes(node.tagName) || node.children.some(hasControl));
}

// Annotate the rendered preview only. Process the outer KaTeX element once, keeping
// the accessible math and the visual formula hidden or revealed together.
export function rehypeRecall(): Transform {
  return (tree, file) => {
    let count = 0;
    const source = String(file);
    const area = (child: Child): Element => ({
      type: "element", tagName: "mark", properties: { dataRecall: ++count }, children: [child],
    });
    function visit(node: Child): Child[] {
      if (node.type === "text" && node.value.includes("==")) {
        // Keep escaped markers in source excerpts and comparisons like a == b == c literal.
        const pos = node.position;
        if (pos && source.slice(pos.start.offset, pos.end.offset).includes("\\=")) return [node];
        const parts: Child[] = [];
        let offset = 0;
        for (const match of node.value.matchAll(/(?<!=)==([^\s=](?:[^=\n]*[^\s=])?)==(?![=])/g)) {
          parts.push({ type: "text", value: node.value.slice(offset, match.index) });
          parts.push(area({ type: "text", value: match[1] }));
          offset = match.index + match[0].length;
        }
        return [...parts, { type: "text", value: node.value.slice(offset) }];
      }
      if (node.type !== "element" || ["a", "code", "pre", "img", "input"].includes(node.tagName)) return [node];
      const styles = node.properties.className;
      if (node.tagName === "span" && Array.isArray(styles) && (styles.includes("katex") || styles.includes("katex-display"))) {
        return [area(node)];
      }
      if (node.tagName === "strong" && !hasControl(node)) return [area(node)];
      node.children = node.children.flatMap(visit);
      return [node];
    }
    const children = tree.children.filter(n => n.type !== "doctype").flatMap(visit);
    tree.children = [{ type: "element", tagName: "section", properties: { dataRecallCount: count }, children }];
  };
}

const Practice = createContext<{ opened: Set<number>; toggle: (id: number) => void } | null>(null);

function RecallSession({ total, children }: { total: number; children: ReactNode }) {
  const { i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const [opened, setOpened] = useState<Set<number> | null>(null);
  const toggle = (id: number) => {
    const next = new Set(opened);
    if (!next.delete(id)) next.add(id);
    setOpened(next);
  };
  const reset = zh ? "全部重新遮挡" : "Hide all areas";

  return (
    <div className="flex h-full min-h-0 flex-col">
      {total > 0 && <div className="flex shrink-0 items-center gap-2 px-3 pb-1 text-xs text-muted-foreground">
        <button type="button" aria-pressed={!!opened} onClick={() => setOpened(opened ? null : new Set())}
          className="inline-flex h-7 items-center gap-1.5 rounded-md px-2 hover:bg-foreground/8 aria-pressed:bg-foreground/10 aria-pressed:text-foreground"
          title={zh ? "遮住加粗文字、高亮和公式，逐个揭晓" : "Hide bold text, highlights and math. Reveal one at a time."}>
          <EyeOff className="size-3.5" />{zh ? "遮挡自测" : "Recall"}
        </button>
        {opened && <>
          <span role="status" className="tabular-nums">{opened.size} / {total}</span>
          <button type="button" title={reset} aria-label={reset} disabled={!opened.size} onClick={() => setOpened(new Set())}
            className="grid size-7 place-items-center rounded-md hover:bg-foreground/8 disabled:opacity-40"><RotateCcw className="size-3.5" /></button>
        </>}
      </div>}
      <div className="ks-prose min-h-0 flex-1 overflow-auto px-4 py-1 text-[15px] leading-relaxed [overflow-wrap:anywhere]" data-testid="quick-note-preview">
        <Practice value={opened ? { opened, toggle } : null}>{children}</Practice>
      </div>
    </div>
  );
}

export const recallComponents: Components = {
  section({ node, children, ...props }) {
    const total = node?.properties.dataRecallCount;
    if (typeof total !== "number") return <section {...props}>{children}</section>;
    return <RecallSession total={total}>{children}</RecallSession>;
  },
  mark: function RecallArea({ node, children }) {
    const practice = useContext(Practice);
    const { i18n } = useTranslation();
    const id = Number(node?.properties.dataRecall);
    const content = node?.children[0];
    const display = content?.type === "element" && Array.isArray(content.properties.className) &&
      content.properties.className.includes("katex-display");
    const answer = content?.type === "text"
      ? <mark className="rounded-sm bg-amber-400/35 text-inherit">{children}</mark> : children;
    if (!practice || !id) return answer;
    const expanded = practice.opened.has(id);
    const label = i18n.language.startsWith("zh")
      ? `${expanded ? "重新遮挡" : "揭开"}第 ${id} 处`
      : `${expanded ? "Hide" : "Reveal"} area ${id}`;
    return (
      <button type="button" title={label} aria-label={expanded ? undefined : label} aria-expanded={expanded}
        onClick={() => practice.toggle(id)}
        className={cn("max-w-full rounded-md px-1 align-baseline outline-offset-2 hover:bg-foreground/15",
          display && "mx-auto my-3 block", expanded ? "min-w-6 bg-foreground/5" : "min-w-12 bg-foreground/10 text-xs font-medium leading-6 tabular-nums")}>
        {expanded ? answer : id}
      </button>
    );
  },
};
