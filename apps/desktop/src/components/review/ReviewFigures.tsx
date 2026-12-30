import { useState } from "react";
import { useQueries, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { ReviewPagePreview } from "./ReviewPagePreview";

const windowSize = 4;
const imageUri = /^data:image\/(?:png|jpe?g|gif|webp|bmp);base64,[a-z0-9+/]+=*$/i;

type Props = {
  owner: string;
  materialId: string;
  revision: string;
  images: string[];
  name: string;
  page: number;
  // Defined only for the matching PDF revision and physical page.
  pdfPageCount?: number;
};

// A single diagram can contain hundreds of layers. Mount only the current
// group so closing it also releases its image URLs and canvas.
export function ReviewFigures(props: Props) {
  const { t } = useTranslation();
  const [start, setStart] = useState(0);
  const n = props.images.length;
  const end = Math.min(n, start + windowSize);
  return (
    <div className="min-w-0 basis-full space-y-1.5">
      {n > windowSize && (
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="ghost" size="sm" data-testid="review-figure-previous"
            disabled={!start} onClick={() => setStart(start - windowSize)}>
            {t("review.v1.previousFigures")}
          </Button>
          <span data-testid="review-figure-position" aria-live="polite">{start + 1}–{end} / {n}</span>
          <Button type="button" variant="ghost" size="sm" data-testid="review-figure-next"
            disabled={end >= n} onClick={() => setStart(end)}>
            {t("review.v1.nextFigures")}
          </Button>
        </div>
      )}
      <Group key={start} {...props} images={props.images.slice(start, end)} />
    </div>
  );
}

function Group({ owner, materialId, revision, images, name, page, pdfPageCount }: Props) {
  const { t } = useTranslation();
  const generation = useStore(materialImportQueue(useQueryClient()).workspace, (state) => state.generation);
  const [errors, setErrors] = useState<Record<number, "fragment" | "damaged">>({});
  const results = useQueries({
    queries: images.map((imageId) => ({
      queryKey: ["reviewImageGet", generation, owner, materialId, revision, imageId],
      queryFn: () => api.reviewImageGet({ materialId, revision, imageId }),
      gcTime: 0,
      staleTime: Infinity,
      retry: false,
    })),
  });
  const figures = results.map((result, i) => {
    const uri = result.isFetching ? undefined : result.data?.dataUri;
    const reason = result.isFetching ? undefined : errors[i] ??
      (result.error || !uri || !imageUri.test(uri) ? "damaged" : undefined);
    return { uri, reason };
  });
  const damaged = figures.some((f) => f.reason === "damaged");
  const fragment = figures.some((f) => f.reason === "fragment");
  return (
    <>
      <div className="flex min-w-0 flex-wrap items-center justify-center gap-2 rounded-md border border-border bg-muted/10">
        {figures.map(({ uri, reason }, i) =>
          reason ? null : uri ? (
            <img key={images[i]} src={uri} alt={name} className="max-h-56 max-w-full object-contain"
              onError={() => setErrors((old) => ({ ...old, [i]: "damaged" }))}
              onLoad={({ currentTarget: img }) => {
                // PDF producers use 1×1 and 2×2 colour swatches with an
                // independent, sometimes enormous, transparency mask.
                if (img.naturalWidth <= 2 && img.naturalHeight <= 2) {
                  setErrors((old) => ({ ...old, [i]: "fragment" }));
                }
              }}
            />
          ) : <span key={images[i]} role="status">{t("common.loading")}</span>
        )}
        {damaged && <span data-testid="review-damaged">{t("review.v1.damaged")}</span>}
        {fragment && <span data-testid="review-fragment">{t("review.v1.fragment")}</span>}
      </div>
      {(damaged || fragment) && pdfPageCount !== undefined && (
        <div className="space-y-1">
          <p className="text-xs text-muted-foreground">{t("review.v1.viewPage")}</p>
          <ReviewPagePreview materialId={materialId} page={page} count={pdfPageCount} name={name} />
        </div>
      )}
    </>
  );
}
