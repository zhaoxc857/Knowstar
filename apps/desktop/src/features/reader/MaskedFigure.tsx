import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { QuickNoteRect } from "@/lib/quickNotesIpc";
import { cn } from "@/lib/utils";

export function maskStyle({ x, y, width, height }: QuickNoteRect) {
  return { left: x * 100 + "%", top: y * 100 + "%", width: width * 100 + "%", height: height * 100 + "%" };
}

interface Props {
  pngBase64: string;
  alt: string;
  masks: readonly QuickNoteRect[];
  revealed?: boolean | ReadonlySet<number>;
  onToggle?: (index: number) => void;
  onError?: () => void;
  onAspectRatio?: (ratio: number) => void;
}

/** Coordinates refer to the cropped image, independent of its displayed size. */
export function MaskedFigure({ pngBase64, alt, masks, revealed = false, onToggle, onError, onAspectRatio }: Props) {
  const { i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const src = useMemo(() => `data:image/png;base64,${pngBase64}`, [pngBase64]);
  return (
    <div className="relative isolate w-full">
      <img src={src} draggable={false} alt={alt}
        onLoad={({ currentTarget }) => {
          if (currentTarget.naturalHeight) onAspectRatio?.(currentTarget.naturalWidth / currentTarget.naturalHeight);
        }}
        className="block h-auto w-full" onError={onError} />
      {masks.map((rect, index) => {
        const open = typeof revealed === "boolean" ? revealed : revealed.has(index);
        const style = maskStyle(rect);
        const appearance = cn(
          "absolute grid place-items-center overflow-hidden rounded-[2px] text-xs font-semibold tabular-nums",
          open ? "border border-dashed border-primary" : "z-[1] bg-primary text-primary-foreground ring-1 ring-inset ring-foreground/15",
        );
        const number = index + 1;
        if (!onToggle) return open ? null : (
          <span key={index} aria-hidden="true" className={appearance} style={style}>{number}</span>
        );
        const label = zh
          ? `${open ? "重新遮挡" : "揭开"}第 ${number} 处`
          : `${open ? "Hide" : "Reveal"} area ${number}`;
        return (
          <button key={index} type="button" aria-label={label} title={label} style={style}
            className={cn(appearance, "cursor-pointer hover:ring-2 hover:ring-inset hover:ring-foreground/50 focus-visible:z-10 focus-visible:outline-2 focus-visible:outline-foreground")}
            onClick={() => onToggle(index)}>
            {!open && number}
          </button>
        );
      })}
    </div>
  );
}
