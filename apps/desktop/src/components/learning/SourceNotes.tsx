import { useQuery } from "@tanstack/react-query";
import { NotebookPen } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useLocation, useNavigate } from "react-router";
import { noteAnchors } from "@/features/quickNotes/noteLinks";
import type { ResolvedChunk } from "@/lib/ipc";
import { quickNotesApi } from "@/lib/quickNotesIpc";
import { type StudyOrigin, studyState } from "./StudyNavigation";

// Mounted only for explicitly opened sources. Never treat a material-wide
// note, a deleted quote or a stale snapshot as a note about this passage.
export function SourceNotes({ materialId, chunks, origin }: {
  materialId: string; chunks: ResolvedChunk[]; origin: StudyOrigin;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const location = useLocation();
  const { data } = useQuery({
    queryKey: ["quick-notes", "source", materialId],
    queryFn: async () => {
      const note = await quickNotesApi.get(materialId);
      return note ? noteAnchors({ note, bodyMarkdown: note.bodyMarkdown, pending: [] }, materialId) : [];
    },
    retry: false,
  });
  const matches = data?.filter(a => chunks.some(c =>
    c.materialId === materialId && c.pageStart <= a.end && c.pageEnd >= a.page));
  if (!matches?.length) return null;
  return <div className="flex flex-wrap gap-2">
    {matches.map(a => <button type="button" key={a.id} title={a.title}
      className="inline-flex min-h-7 max-w-full items-center gap-1 text-xs text-primary-text hover:underline"
      onClick={() => void navigate("/notes?" + new URLSearchParams({ material: materialId, ref: a.id }),
        { state: studyState(location, origin) })}>
      <NotebookPen className="size-3.5 shrink-0" />
      <span className="truncate">{t("studyLinks.openNote", { page: a.page })}{a.title && " · " + a.title}</span>
    </button>)}
  </div>;
}
