import { useTranslation } from "react-i18next";
import { ANNOTATION_COLORS, isCustomColor, type AnnotationColor } from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { annotationInk } from "./pageMarkup";

interface Props {
  id: string;
  value: AnnotationColor;
  onChange: (color: AnnotationColor) => void;
  disabled?: boolean;
  toolbar?: boolean;
  quickApply?: boolean;
}

export function AnnotationColorPicker({ id, value, onChange, disabled, toolbar, quickApply }: Props) {
  const { t } = useTranslation();
  const custom = isCustomColor(value);
  const label = t("reader.annotations.colors.custom");
  return (
    <div className={cn("flex shrink-0 items-center", !toolbar && "gap-1")}>
      {ANNOTATION_COLORS.map(color => (
        <button
          key={color}
          type="button"
          disabled={disabled}
          data-testid={`${id}-${color}`}
          aria-label={t(`reader.annotations.colors.${color}`)}
          title={t(`reader.annotations.colors.${color}`)}
          aria-pressed={quickApply ? undefined : color === value}
          tabIndex={toolbar && color !== value ? -1 : 0}
          onClick={() => onChange(color)}
          className={cn("inline-flex items-center justify-center rounded-md hover:bg-foreground/10",
            toolbar ? "size-6 @min-[640px]/document:size-7 @min-[740px]/document:size-8" : "size-5")}
        >
          <span
            className={cn("rounded-full transition-transform hover:scale-110", toolbar ? "size-3.5" : "size-4",
              !quickApply && color === value && "outline-1 outline-offset-2 outline-foreground")}
            style={{ backgroundColor: annotationInk(color) }}
          />
        </button>
      ))}
      <label className="relative inline-grid size-6 place-items-center rounded-md hover:bg-foreground/10 has-[:focus-visible]:outline" title={label}>
        <span
          className="grid size-[18px] place-items-center rounded-full"
          style={{ background: "conic-gradient(#ef476f,#ffb703,#4cc963,#19b9cf,#6366f1,#c85ccc,#ef476f)" }}
        >
          <span className="size-3 rounded-full border border-background bg-background"
            style={custom ? { backgroundColor: value } : undefined} />
        </span>
        <input
          type="color"
          data-testid={`${id}-custom`}
          aria-label={label}
          value={annotationInk(value)}
          disabled={disabled}
          className="absolute inset-0 size-full cursor-pointer opacity-0"
          onMouseDown={e => e.preventDefault()}
          onChange={e => { if (isCustomColor(e.target.value)) onChange(e.target.value); }}
        />
      </label>
    </div>
  );
}
