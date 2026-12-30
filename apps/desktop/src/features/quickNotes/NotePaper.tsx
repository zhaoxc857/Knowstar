import { Check } from "lucide-react";
import { useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { create } from "zustand";
import { contrastInk, isHex, mixHex, type Hex } from "@/lib/color";
import { PaperPalette } from "./PaperPalette";
import "./quickNoteWindow.css";

const presets = {
  yellow: "#ffda61", mint: "#79deb6", blue: "#8bcafa", rose: "#ffa8b8", lilac: "#c7acfc",
} as const;
type Preset = keyof typeof presets;
type Paper = Preset | Hex;
const colors = Object.keys(presets) as Preset[];
type PaperSettings = { color: Paper; opacity: number };

// Only the five original papers are tinted according to the app theme.
function sheet(paper: Paper, dark: boolean) {
  if (isHex(paper)) return paper;
  return dark ? mixHex(presets[paper], "#201f1e", 0.18) : mixHex(presets[paper], "#ffffff", 0.31);
}

export function paperStyle({ color, opacity }: PaperSettings): CSSProperties & Record<`--${string}`, string> {
  const variables = { "--paper-opacity": `${opacity}%` };
  return isHex(color) ? {
    ...variables, "--paper-color": color, "--sheet": color, "--ink": contrastInk(color),
  } : {
    ...variables, "--paper-color": presets[color], "--sheet-light": sheet(color, false), "--sheet-dark": sheet(color, true),
  };
}

// Keep the old color key and format. These per-material display preferences
// are independent of note edits and never increment a note revision.
function paperPreference<T>(key: string, fallback: T, valid: (value: unknown) => value is T) {
  const values = new Map<string, T>();
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "{}");
    for (const [id, value] of Object.entries(saved)) if (valid(value)) values.set(id, value);
  } catch { /* Use defaults if storage is corrupt or unavailable. */ }

  const useValues = create(() => values);
  return {
    useValue(id: string) {
      return useValues(saved => saved.get(id) ?? fallback);
    },
    set(id: string, value: T) {
      if (!valid(value) || (useValues.getState().get(id) ?? fallback) === value) return;
      const next = new Map(useValues.getState());
      if (value === fallback) next.delete(id);
      else next.set(id, value);
      useValues.setState(next, true);
      try {
        localStorage.setItem(key, JSON.stringify(Object.fromEntries(next)));
      } catch { /* Keep the in-memory preference. */ }
    },
  };
}

const paperColor = paperPreference<Paper>("knowstar.quickNotePapers", "yellow",
  (value): value is Paper => isHex(value) || colors.some(color => color === value));
const paperOpacity = paperPreference<number>("knowstar.quickNotePaperOpacity", 100,
  (value): value is number => typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= 100);

export function useNotePaper(materialId: string): PaperSettings {
  return { color: paperColor.useValue(materialId), opacity: paperOpacity.useValue(materialId) };
}

export function PaperColors({ materialId }: { materialId: string }) {
  const { t } = useTranslation();
  const { color: selected, opacity } = useNotePaper(materialId);
  const [picker, setPicker] = useState<{ anchor: HTMLButtonElement; original: PaperSettings; hex: Hex } | null>(null);
  const custom = isHex(selected);
  const label = t("quickNoteWindow.custom");
  return (
    <div role="group" aria-label={t("quickNoteWindow.color")} className="ks-paper-colors flex shrink-0 items-center">
      {colors.map(color => (
        <button type="button" key={color} data-testid={`quick-note-paper-${color}`}
          aria-label={t(`quickNoteWindow.${color}`)} title={t(`quickNoteWindow.${color}`)}
          aria-pressed={selected === color} onMouseDown={event => event.preventDefault()}
          onClick={() => paperColor.set(materialId, color)}>
          <span style={{ background: presets[color] }}>{selected === color && <Check aria-hidden size={11} strokeWidth={3} />}</span>
        </button>
      ))}
      <button type="button" data-testid="quick-note-paper-custom" aria-label={label} title={label}
        aria-haspopup="dialog" aria-expanded={!!picker} aria-pressed={custom}
        onMouseDown={event => event.preventDefault()}
        onClick={event => setPicker(picker ? null : {
          anchor: event.currentTarget, original: { color: selected, opacity },
          hex: sheet(selected, !!event.currentTarget.closest(".dark")),
        })}>
        <span className="ks-paper-spectrum">
          <i style={{ background: custom ? selected : "var(--sheet)" }} />
        </span>
      </button>
      {picker && <PaperPalette anchor={picker.anchor} initial={picker.hex}
        opacity={opacity} onOpacityChange={value => paperOpacity.set(materialId, value)}
        onChange={hex => paperColor.set(materialId, hex)}
        onRestore={() => {
          paperColor.set(materialId, picker.original.color);
          paperOpacity.set(materialId, picker.original.opacity);
        }}
        onClose={() => setPicker(null)} />}
    </div>
  );
}
