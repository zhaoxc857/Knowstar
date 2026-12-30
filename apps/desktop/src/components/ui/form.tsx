import {
  createElement,
  forwardRef,
  type InputHTMLAttributes,
  type LabelHTMLAttributes,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import { cn } from "@/lib/utils";

const field =
  "ks-glass-field w-full rounded-lg border px-3 text-sm placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50";

export const Input = forwardRef<HTMLInputElement, InputHTMLAttributes<HTMLInputElement>>(
  ({ className, ...props }, ref) => (
    <input ref={ref} className={cn(field, "h-9", className)} {...props} />
  ),
);
Input.displayName = "Input";

export const Textarea = forwardRef<HTMLTextAreaElement, TextareaHTMLAttributes<HTMLTextAreaElement>>(
  ({ className, ...props }, ref) => (
    <textarea ref={ref} className={cn(field, "py-2", className)} {...props} />
  ),
);
Textarea.displayName = "Textarea";

type SelectProps = SelectHTMLAttributes<HTMLSelectElement> & { variant?: "field" | "inline" };

export const supportsPicker = "HTMLSelectedContentElement" in globalThis &&
  CSS.supports("appearance", "base-select") && CSS.supports("selector(select:open)");

export const Select = forwardRef<HTMLSelectElement, SelectProps>(
  ({ className, children, variant = "field", onKeyDown, ...props }, ref) => {
    const custom = supportsPicker && !props.multiple && (props.size ?? 1) <= 1;
    return (
      <select
        ref={ref}
        className={cn(variant === "field" && [field, "h-9"], custom && "ks-select", className)}
        {...props}
        onKeyDown={(event) => {
          // Escape dismisses the open picker before the dialog containing it.
          if (custom && event.key === "Escape" && event.currentTarget.matches(":open")) {
            event.stopPropagation();
          }
          onKeyDown?.(event);
        }}
      >
        {custom && (
          <button type="button" className="text-left">
            {createElement("selectedcontent", {
              className: "block truncate",
              // WebView2 copies on selection, but not when the same option is renamed or translated.
              ref: (label: HTMLElement | null) => {
                const option = label?.closest("select")?.selectedOptions[0];
                if (!label || !option) return;
                if (option.childElementCount || label.childElementCount) {
                  // Preserve typeset labels. textContent merges the accessible
                  // MathML, its TeX source and the visual glyphs into one string.
                  const nodes = Array.from(option.childNodes);
                  if (label.childNodes.length !== nodes.length ||
                    nodes.some((node, i) => !node.isEqualNode(label.childNodes[i]))) {
                    label.replaceChildren(...nodes.map(node => node.cloneNode(true)));
                  }
                } else if (label.textContent !== option.textContent) {
                  label.textContent = option.textContent;
                }
              },
            })}
          </button>
        )}
        {children}
      </select>
    );
  },
);
Select.displayName = "Select";

export function Label({ className, ...props }: LabelHTMLAttributes<HTMLLabelElement>) {
  return <label className={cn("text-sm font-medium leading-snug", className)} {...props} />;
}
