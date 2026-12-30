import { useStudyArea } from "@/features/studyCapture/areas";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { Eye, ScanSearch, SquareArrowOutUpRight, ZoomIn, ZoomOut } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useReviewSeconds } from "@/features/review/useReviewSeconds";
import { recordPace } from "@/features/review/sprintPlanner";
import { useErrorText } from "@/lib/errors";
import { figureApi } from "@/lib/figureIpc";
import { api, type FsrsRating, type ReviewCardView, type ReviewSubmitResult } from "@/lib/ipc";
import { invalidateAfterReviewRating } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";
import { MaskedFigure } from "./MaskedFigure";

interface Props {
  card: Pick<ReviewCardView, "id">;
  openBook?: boolean;
  onRated?: (result: ReviewSubmitResult) => void;
  onPendingChange?: (pending: boolean) => void;
  onSkip?: () => void;
}

export function VisualReviewer(props: Props) {
  return <VisualQuestion key={props.card.id} {...props} />;
}

function VisualQuestion({ card, openBook, onRated, onPendingChange, onSkip }: Props) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const qc = useQueryClient();
  const errorText = useErrorText();
  const elapsed = useReviewSeconds();
  const [response, setResponse] = useState("");
  const [independent, setIndependent] = useState(false);
  const [broken, setBroken] = useState(false);
  const [ratio, setRatio] = useState(0);
  const [zoomed, setZoomed] = useState(false);
  const query = useQuery({
    queryKey: ["figureReview", card.id],
    queryFn: () => figureApi.get(card.id),
    gcTime: 0, retry: false, refetchOnWindowFocus: false,
  });
  const q = query.data;
  const reveal = useMutation({
    mutationFn: (rep: number) => figureApi.reveal(card.id, rep, response, !!openBook || (!!q?.hasAnswer && !independent)),
    onMutate: () => onPendingChange?.(true),
    onSettled: () => onPendingChange?.(false),
  });
  const result = q?.previous ?? reveal.data;
  const rate = useMutation({
    mutationFn: async ({ rating, id }: { rating: FsrsRating; id: string }) => {
      const seconds = elapsed();
      const saved = await api.reviewSubmitRating(card.id, rating, seconds, id);
      recordPace("card", seconds);
      return saved;
    },
    onMutate: () => onPendingChange?.(true),
    onSuccess: async saved => {
      await invalidateAfterReviewRating(qc);
      onRated?.(saved);
    },
    onSettled: () => onPendingChange?.(false),
  });
  const pending = rate.isPending || reveal.isPending;
  const studyArea = useStudyArea(q && !broken && !query.error && !pending
    ? { kind: "review", entityId: card.id, materialId: q.materialId } : null);
  const failure = rate.error ?? reveal.error;
  const skip = onSkip && <Button type="button" size="sm" variant="ghost" disabled={pending} onClick={onSkip}>
    {zh ? "跳过" : "Skip"}
  </Button>;
  if (query.isPending) return <p role="status" className="p-3 text-sm">{t("common.loading")}</p>;
  if (!q || broken || query.error) return (
    <div role="alert" className="space-y-2 rounded-xl border border-border p-4 text-sm">
      <p>{zh ? "无法核对题图或原页，未判分。请检查资料是否变更。" : "Image or page unavailable. Check the source. No score recorded."}</p>
      <Button type="button" variant="outline" size="sm" onClick={() => { setBroken(false); void query.refetch(); }}>
        {t("quickNotes.retry")}
      </Button>{skip}
    </div>
  );
  const outcomes = zh
    ? { independent: "独立回忆与参考答案一致", assisted: "借助提示或先看原图", ungraded: "未自动判分，请对照原图" }
    : { independent: "Unaided recall matched the key", assisted: "Used a hint or revealed first", ungraded: "Ungraded · check the image" };
  const zoomLabel = zoomed ? (zh ? "适应窗口" : "Fit image") : (zh ? "放大题图" : "Zoom in");
  // Scale the image and its masks as one box, including on very tall crops.
  const width = zoomed ? "max(150%, 760px)" : ratio ? "min(100%, " + (openBook ? 30 : 42) * ratio + "dvh)" : "100%";
  return (
    <section data-study-area={studyArea} data-testid="visual-review" className={cn("@container/figure p-3 text-sm [overflow-wrap:anywhere]",
      openBook ? "space-y-2" : "space-y-3 rounded-xl border border-border bg-card")}>
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        <ScanSearch aria-hidden className="size-4 shrink-0 text-primary-text" />
        <strong className="shrink-0 text-foreground">{zh ? "遮挡自测" : "Image recall"}</strong>
        {!openBook && <span className="truncate" title={q.materialTitle}>{q.materialTitle}</span>}
        <span className="ml-auto shrink-0">{t("quickNotes.page", { page: q.page })}</span>
        <Button type="button" size="icon" variant="ghost" className="size-7 shrink-0" aria-label={zoomLabel}
          title={zoomLabel} onClick={() => setZoomed(!zoomed)}>{zoomed ? <ZoomOut /> : <ZoomIn />}</Button>
      </div>
      <div className="max-h-[50dvh] overflow-auto rounded-lg border border-border bg-muted/40">
        <div className="mx-auto bg-white" style={{ width }}>
          <MaskedFigure pngBase64={q.pngBase64} masks={[q.mask]} revealed={!!result} onAspectRatio={setRatio}
            alt={zh ? "课件截图" : "Source excerpt"} onError={() => setBroken(true)} />
        </div>
      </div>
      {failure && <p role="alert" className="text-xs text-destructive">{errorText(failure)}</p>}
      {!result ? (
        <form className="space-y-2" onSubmit={e => {
          e.preventDefault();
          if (!pending) reveal.mutate(q.rep);
        }}>
          <label className="block font-medium">
            {zh ? "遮挡处写的是什么？" : "What is hidden?"}
            <textarea rows={2} maxLength={300} value={response} disabled={pending}
              onChange={e => setResponse(e.target.value)}
              placeholder={zh ? "输入答案，或直接揭开核对" : "Enter your answer or reveal to check"}
              className="mt-2 block w-full resize-y rounded-lg border border-input bg-background px-3 py-2 font-normal focus-visible:outline-primary" />
          </label>
          {openBook ? <p className="text-xs text-muted-foreground">
            {zh ? "在原页核对会记为有提示练习。" : "Checking on the source page counts as assisted."}
          </p> : q.hasAnswer ? (
            <label className="flex items-start gap-2 py-1 text-xs leading-5 text-muted-foreground">
              <input type="checkbox" checked={independent} disabled={pending} className="mt-1 accent-primary"
                onChange={e => setIndependent(e.target.checked)} />
              {zh ? "我独立作答，未看提示或图中其他位置的答案" : "I answered without hints or a visible answer elsewhere."}
            </label>
          ) : <p className="text-xs text-muted-foreground">{zh ? "未录入参考答案，仅对照原图自评。" : "No key supplied. Check against the image."}</p>}
          <div className="flex items-center gap-2">
            <Button type="submit" size="sm" disabled={pending}>
              <Eye className="size-4" />
              {response.trim() ? (zh ? "提交并核对" : "Submit & check") : (zh ? "先看原图" : "Reveal first")}
            </Button>{skip}
          </div>
        </form>
      ) : (
        <div className="space-y-3">
          <div className="space-y-1.5 rounded-lg bg-muted/60 p-3 text-xs leading-5">
            <p role="status" className="font-medium text-primary-text">{outcomes[result.outcome]}</p>
            {result.response && <p className="whitespace-pre-wrap">{zh ? "首答　" : "First answer · "}<DocExcerpt text={result.response} /></p>}
            {result.answer && <p className="whitespace-pre-wrap">{zh ? "制卡时填写　" : "Author’s key · "}<DocExcerpt text={result.answer} /></p>}
            <div className="flex flex-wrap justify-between gap-2 text-muted-foreground">
              <span>{zh ? "本图独立匹配次数 " : "Unaided matches on this card · "}{q.independentCount + Number(result.outcome === "independent")}</span>
              {!openBook && <Link className="inline-flex items-center gap-1 text-primary-text hover:underline"
                to={"/reader/" + encodeURIComponent(q.materialId) + "?page=" + q.page}>
                {zh ? "回到原页" : "Source page"}<SquareArrowOutUpRight className="size-3" />
              </Link>}
            </div>
          </div>
          <p className="text-xs text-muted-foreground">{zh ? "选择自评后才会安排下次复习。" : "Choose a rating to schedule the next review."}</p>
          <div className="grid grid-cols-2 gap-2 @min-[420px]/figure:grid-cols-4">
            {([1, 2, 3, 4] as const).map(rating => (
              <Button type="button" key={rating} size="sm" variant="outline" disabled={pending || rate.isSuccess}
                data-testid={"review-rate-" + rating} onClick={() => rate.mutate({ rating, id: result.attemptId })}>
                {t("review.flashcards.ratings." + rating)}
              </Button>
            ))}
          </div>
          {skip}
        </div>
      )}
    </section>
  );
}
