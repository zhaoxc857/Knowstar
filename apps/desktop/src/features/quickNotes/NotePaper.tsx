import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { create } from "zustand";
import "./quickNoteWindow.css";

const colors = ["yellow", "mint", "blue", "rose", "lilac"] as const;
type Paper = (typeof colors)[number];
const key = "knowstar.quickNotePapers";

// Paper is a local display preference. Changing it must never edit a note,
// increment its revision, or require a writable notes database.
function readPapers(): Map<string, Paper> {
  const papers = new Map<string, Paper>();
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "{}");
    for (const [id, color] of Object.entries(saved)) {
      if (colors.some(c => c === color)) papers.set(id, color as Paper);
    }
  } catch { /* Use yellow if storage is corrupt or unavailable. */ }
  return papers;
}

const usePapers = create(() => readPapers());
export function useNotePaper(materialId: string) {
  return usePapers(papers => papers.get(materialId) ?? "yellow");
}

function setPaper(materialId: string, color: Paper) {
  const papers = new Map(usePapers.getState());
  if (color === "yellow") papers.delete(materialId);
  else papers.set(materialId, color);
  usePapers.setState(papers, true);
  try {
    localStorage.setItem(key, JSON.stringify(Object.fromEntries(papers)));
  } catch { /* Keep the in-memory preference. */ }
}

export function PaperColors({ materialId }: { materialId: string }) {
  const { t } = useTranslation();
  const selected = useNotePaper(materialId);
  return (
    <div role="group" aria-label={t("quickNoteWindow.color")} className="ks-paper-colors flex shrink-0 items-center">
      {colors.map(color => (
        <button type="button" key={color} data-testid={`quick-note-paper-${color}`}
          aria-label={t(`quickNoteWindow.${color}`)} title={t(`quickNoteWindow.${color}`)}
          aria-pressed={selected === color} onMouseDown={event => event.preventDefault()}
          onClick={() => setPaper(materialId, color)}>
          <span data-paper={color}>{selected === color && <Check aria-hidden size={11} strokeWidth={3} />}</span>
        </button>
      ))}
    </div>
  );
}
