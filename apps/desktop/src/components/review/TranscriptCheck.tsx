import { memo, useDeferredValue, useLayoutEffect, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { normalizeKnowStarMarkdown } from "@/components/docPlugins";
import { mathOptions, rehypeStudyMath } from "@/components/studyMath";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { validCorrection, type TranscriptReq } from "@/lib/reviewIpc";

// The recognized page is untrusted. Keep tables, code and math, but never
// activate a link, image, document directive or diagram from the transcript.
const TranscriptPreview = memo(function TranscriptPreview({ text }: { text: string }) {
  return (
    <div data-testid="review-transcript-preview"
      className="ks-prose min-w-0 max-h-[36vh] overflow-auto rounded-md border bg-background p-3 text-sm [overflow-wrap:anywhere]">
      <ReactMarkdown remarkPlugins={[remarkGfm, remarkMath]}
        rehypePlugins={[rehypeStudyMath, [rehypeKatex, mathOptions]]}
        disallowedElements={["a", "img", "input"]} unwrapDisallowed skipHtml>
        {normalizeKnowStarMarkdown(text)}
      </ReactMarkdown>
    </div>
  );
});

// The provider's literal marker is part of the source. Work on the control's
// value so Windows line endings and UTF-16 selection offsets agree.
function selectUnclear(input: HTMLTextAreaElement, from = input.selectionEnd) {
  const markers = Array.from(input.value.matchAll(/\[unclear\]/gi));
  const match = markers.find((m) => m.index >= from) ?? markers[0];
  if (!match) return;
  const end = match.index + match[0].length;
  input.focus();
  input.setSelectionRange(match.index, end);
  if (input.scrollHeight <= input.clientHeight) return;

  // WebView2 selects offscreen text without scrolling. Measure the same wrapped
  // lines in a hidden control at the live content width, including after resize.
  const meter = input.cloneNode(false) as HTMLTextAreaElement;
  Object.assign(meter.style, {
    position: "fixed", top: "0", visibility: "hidden", overflow: "hidden",
    width: input.clientWidth + "px", boxSizing: "border-box", border: "0",
    height: "0", minHeight: "0",
  });
  meter.value = input.value.slice(0, end);
  input.after(meter);
  const bottom = meter.scrollHeight;
  meter.remove();
  input.scrollTop = bottom - input.clientHeight / 2;
}

type CheckProps = {
  req: TranscriptReq;
  draft?: string;
  onEdit: (text?: string) => void;
  onSave: (text: string) => void;
  error: unknown;
};

export function TranscriptCheck({ req, draft, onEdit, onSave, error }: CheckProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const workspace = materialImportQueue(useQueryClient()).workspace;
  const { generation, restoring } = useStore(workspace);
  const { data, error: readError, refetch } = useQuery({
    queryKey: ["reviewTranscript", generation, req.materialId, req.revision, req.page],
    queryFn: () => api.reviewTranscriptGet(req),
    enabled: !restoring,
    retry: false,
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  const input = useRef<HTMLTextAreaElement>(null);
  const findOnOpen = useRef(false);
  const unclear = (draft ?? data?.text)?.match(/\[unclear\]/gi)?.length ?? 0;
  useLayoutEffect(() => {
    if (findOnOpen.current && input.current) {
      findOnOpen.current = false;
      selectUnclear(input.current, 0);
    }
  }, [draft]);
  const valid = draft === undefined || validCorrection(draft);
  const preview = useDeferredValue(valid ? draft ?? data?.text : undefined);

  if (readError) return (
    <div role="alert" className="flex flex-wrap items-center gap-2 text-destructive">
      {errorText(readError)}
      <Button type="button" size="sm" variant="outline" onClick={() => void refetch()}>
        {t("common.retry")}
      </Button>
    </div>
  );
  if (!data) return <p role="status">{t("common.loading")}</p>;
  return (
    <div className="min-w-0 space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium">{t("review.v1.transcript")}</span>
        {data.edited && (
          <span data-testid="review-transcript-mark" className="rounded bg-muted px-1.5 py-1">
            {t("review.v1.transcriptEdited")}
          </span>
        )}
        {unclear > 0 && (
          <Button type="button" size="sm" variant="outline" data-testid="review-transcript-find"
            onClick={() => {
              if (input.current) return selectUnclear(input.current);
              findOnOpen.current = true;
              onEdit(data.text);
            }}>
            {t("review.v1.transcriptFind", { n: unclear })}
          </Button>
        )}
        {draft === undefined ? (
          <Button type="button" size="sm" variant="outline" data-testid="review-transcript-edit"
            onClick={() => onEdit(data.text)}>
            {t("review.v1.transcriptEdit")}
          </Button>
        ) : (
          <>
            <Button type="button" size="sm" data-testid="review-transcript-save"
              disabled={!valid || data.text.trim() === draft.trim()} onClick={() => onSave(draft.trim())}>
              {t("review.v1.transcriptSave")}
            </Button>
            <Button type="button" size="sm" variant="ghost" data-testid="review-transcript-cancel"
              onClick={() => onEdit()}>
              {t("common.cancel")}
            </Button>
          </>
        )}
      </div>
      {unclear > 0 && (
        <p className="text-muted-foreground" data-testid="review-transcript-uncertainty">
          {t("review.v1.transcriptUncertainty")}
        </p>
      )}
      {draft !== undefined && (
        <>
          <p className="text-muted-foreground">{t("review.v1.transcriptHint")}</p>
          <textarea ref={input} data-testid="review-transcript-input" aria-label={t("review.v1.transcriptEdit")}
            aria-invalid={!valid} spellCheck={false} value={draft} onChange={(e) => onEdit(e.target.value)}
            className="block max-h-[50vh] min-h-32 w-full resize-y rounded-md border bg-background p-2 font-mono text-sm" />
          {!valid && <p role="alert" className="text-destructive">{t("review.v1.transcriptLimit")}</p>}
          {!!error && (
            <p role="alert" className="text-destructive" data-testid="review-transcript-error">
              {errorText(error)}
            </p>
          )}
        </>
      )}
      {preview && <TranscriptPreview text={preview} />}
    </div>
  );
}
