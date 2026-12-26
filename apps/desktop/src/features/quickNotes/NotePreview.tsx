import { useQuery } from "@tanstack/react-query";
import ReactMarkdown from "react-markdown";
import remarkMath from "remark-math";
import remarkGfm from "remark-gfm";
import rehypeKatex from "rehype-katex";
import { useTranslation } from "react-i18next";
import { quickNotesApi, type QuickNoteRef } from "@/lib/quickNotesIpc";

function Attachment({ noteId, item, label }: { noteId?: string; item: QuickNoteRef; label: string }) {
  const { t } = useTranslation();
  const image = useQuery({
    queryKey: ["note-image", noteId, item.attachmentId],
    enabled: !!noteId && !!item.attachmentId && !item.pngBase64,
    queryFn: () => quickNotesApi.getAttachment(noteId!, item.attachmentId!),
    staleTime: Infinity,
  });
  const src = item.pngBase64 ? `data:image/png;base64,${item.pngBase64}` : image.data;
  if (!src?.startsWith("data:image/png;base64,")) {
    return <span>{image.isLoading ? t("common.loading") : t("quickNotes.imageMissing")}</span>;
  }
  return <img src={src} alt={label} className="my-1 block max-w-full rounded-md" />;
}

export function NotePreview({ body, refs, noteId, onJump }: {
  body: string;
  refs: QuickNoteRef[];
  noteId?: string;
  onJump: (ref: QuickNoteRef) => void;
}) {
  const { t } = useTranslation();
  const index = new Map(refs.map(ref => ["ks-note-ref:" + ref.id, ref]));
  const render = (url: string | undefined, label: React.ReactNode) => {
    const ref = index.get(url ?? "");
    if (!ref) return <span>{label}</span>;
    if (ref.kind === "tutor") {
      return (
        <strong className="text-primary-text">
          {t("quickNotes.aiSource")}{ref.sourceStatus === "missing" && ` · ${t("quickNotes.aiMissing")}`}
        </strong>
      );
    }
    const disabled = ref.sourceStatus === "missing" || ref.sourceStatus === "changed";
    return (
      <button type="button" disabled={disabled} onClick={() => onJump(ref)}
        className="max-w-full text-left text-primary-text underline decoration-current/40 underline-offset-2 disabled:text-muted-foreground">
        {ref.kind === "image" && <Attachment item={ref} label={String(label)} noteId={noteId} />}
        {label}{disabled && ` · ${t(`quickNotes.${ref.sourceStatus}`)}`}
      </button>
    );
  };
  return (
    <div className="ks-prose h-full overflow-auto px-4 py-1 text-[15px] leading-relaxed [overflow-wrap:anywhere]" data-testid="quick-note-preview">
      <ReactMarkdown
        skipHtml remarkPlugins={[remarkMath, remarkGfm]}
        rehypePlugins={[[rehypeKatex, { trust: false, strict: false, throwOnError: false, maxSize: 20 }]]}
        urlTransform={url => index.has(url) ? url : ""}
        components={{
          a: ({ href, children }) => render(href, children),
          img: ({ src, alt }) => render(typeof src === "string" ? src : undefined, alt),
        }}
      >{body}</ReactMarkdown>
    </div>
  );
}
