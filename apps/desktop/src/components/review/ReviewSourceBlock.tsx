import { ReviewFigures } from "./ReviewFigures";
import { useLayoutEffect, useState } from "react";
import { ReviewPagePreview } from "./ReviewPagePreview";
import { hasBitWidthMismatch, pageRanges, partialLabel } from "./selection";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { api, type ArtifactSummary } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import type { ReviewMeta } from "@/lib/reviewIpc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { Button } from "@/components/ui/button";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import type { ReviewContext, useReviewPublication } from "./reviewMeta";

type Reference = ReviewMeta["refs"][number];

export function ReviewVersion({
  review,
  publication,
  items,
}: {
  review?: ReviewContext;
  publication: ReturnType<typeof useReviewPublication>;
  items: ArtifactSummary[];
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const baseId = review?.meta.baseArtifactId;
  const current = publication.detail?.summary;
  const base =
    baseId &&
    current &&
    baseId !== current.id &&
    items.find((item) => item.id === baseId && item.courseId === current.courseId);
  return (
    <>
      {publication.error && (
        <p className="text-xs text-destructive" role="alert" data-testid="review-version-error">
          {errorText(publication.error)}
        </p>
      )}
      {review && (
        <div
          data-testid="review-version"
          className="mb-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground [overflow-wrap:anywhere]"
        >
          {t(
            review.meta.kind === "personal"
              ? "review.v1.personalVersion"
              : "review.v1.generalVersion",
          )}{" "}
          · {review.artifactId}
          {base && (
            <Button
              size="sm"
              type="button"
              variant="outline"
              data-testid="review-version-base"
              disabled={publication.pending}
              onClick={() => publication.select(base)}
            >
              {t("review.v1.generalVersion")} · {base.id}
            </Button>
          )}
        </div>
      )}
      {current && review?.meta.kind !== "personal" && (
        <AppendPersonal
          key={current.id}
          item={current}
          review={review}
          pending={publication.pending}
        />
      )}
    </>
  );
}

function AppendPersonal({
  item,
  review,
  pending,
}: {
  item: ArtifactSummary;
  review?: ReviewContext;
  pending: boolean;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const { courseId, detailTier: detail, outLang } = item;
  const eligible =
    review?.meta.kind === "general" &&
    review.artifactId === item.id &&
    courseId &&
    (detail === "brief" || detail === "standard" || detail === "deep") &&
    (outLang === "zh-CN" || outLang === "en-US");
  return (
    <div className="mb-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <Button
        type="button"
        variant="outline"
        size="sm"
        data-testid="review-append-personal"
        disabled={!eligible || pending}
        onClick={() => setOpen(true)}
      >
        {t("review.v1.appendPersonal")}
      </Button>
      {eligible ? (
        <ReviewDocGeneratorModal
          isOpen={open}
          onClose={() => setOpen(false)}
          scopeKind="course"
          scopeId={courseId}
          scopeLabel={item.title + " · " + item.id}
          base={{ artifactId: item.id, parts: review.meta.parts, detail, outLang }}
          materials={[]}
        />
      ) : (
        <span>{t("review.v1.appendUnavailable")}</span>
      )}
    </div>
  );
}

// The same physical slide can contribute a text chunk and many images.
// Resolve its keys once per publication, preserving the original evidence order.
type RefIndex = { byKey: Map<string, Reference>; frequency: Map<string, number> };
const publications = new WeakMap<Reference[], RefIndex>();

function pageGroups(refs: Reference[], keys: string[]) {
  let index = publications.get(refs);
  if (!index) {
    const byKey = new Map<string, Reference>();
    const frequency = new Map<string, number>();
    for (const ref of refs) {
      byKey.set(ref.key, ref);
      if (ref.imageId) frequency.set(ref.imageId, (frequency.get(ref.imageId) ?? 0) + 1);
    }
    index = { byKey, frequency };
    publications.set(refs, index);
  }
  const groups = new Map<string, { item: Reference; images: string[]; initial: number }>();
  const { byKey, frequency } = index;
  for (const key of keys) {
    const ref = byKey.get(key);
    if (!ref) return null;
    const id = JSON.stringify([ref.materialId, ref.revision, ref.page]);
    const group = groups.get(id) ?? { item: ref, images: [], initial: 0 };
    const { images, initial } = group;
    // A logo or template repeated throughout the slides is rarely the diagram.
    if (ref.imageId && !images.includes(ref.imageId)) {
      if (images.length && frequency.get(ref.imageId)! < frequency.get(images[initial])!) {
        group.initial = images.length;
      }
      images.push(ref.imageId);
    }
    groups.set(id, group);
  }
  return Array.from(groups.values());
}

export function ReviewSourceBlock({ review, keys }: { review: ReviewContext; keys: string[] }) {
  // Resolve and validate all keys in one indexed pass, before mounting any
  // query consumers. A single unknown key invalidates the complete block.
  const groups = pageGroups(review.meta.refs, keys);
  return groups?.length ? <SourceList review={review} groups={groups} /> : null;
}

function SourceList({ review, groups }: {
  review: ReviewContext;
  groups: NonNullable<ReturnType<typeof pageGroups>>;
}) {
  const { generation, restoring } = useStore(materialImportQueue(useQueryClient()).workspace);
  if (restoring) return null;
  return (
    <section
      data-testid="review-source"
      className="not-prose my-3 space-y-2 rounded-lg border bg-muted/15 p-3 text-xs"
    >
      {groups.map((group) => (
        <SourceItem
          key={JSON.stringify([generation, review.artifactId, group.item.key, group.images])}
          {...group}
          review={review}
          generation={generation}
        />
      ))}
    </section>
  );
}

function sourceOptions(generation: number, materialId: string) {
  return {
    queryKey: ["reviewSourceList", generation, [materialId]],
    queryFn: () => api.reviewSourceList({ materialIds: [materialId] }),
    retry: false,
  };
}

function SourceItem({
  item,
  images,
  initial,
  review,
  generation,
}: {
  item: Reference;
  images: string[];
  initial: number;
  review: ReviewContext;
  generation: number;
}) {
  const { t } = useTranslation();
  const { materialId, materialTitle, page, revision, state } = item;
  const [expanded, setExpanded] = useState(false);
  const [fullPage, setFullPage] = useState(false);
  const [position, setPosition] = useState(initial);
  const imageId = images[position];
  const sources = useQuery(sourceOptions(generation, materialId));
  const source = sources.data?.find((row) => row.materialId === materialId);
  const current = source?.revision === revision ? source.pages[page - 1] : undefined;
  const readerPage = current?.readerPage;
  const label = state === "partial" ? partialLabel(sources.isError ? undefined : current) : state;
  const preview = source?.pdfPreview && readerPage === page && !sources.isError && !sources.isFetching;
  const name = materialTitle + " · " + t("reader.annotations.pageLabel", { page });
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <button
          className="break-words text-left font-medium text-primary hover:underline disabled:text-muted-foreground"
          type="button"
          data-testid="review-original"
          data-review-jump={item.key}
          disabled={!readerPage || sources.isFetching || sources.isError}
          onClick={(event) => {
            if (readerPage && readerPage >= 1) review.navigatePage(materialId, readerPage, event.currentTarget);
          }}
        >
          {name}
        </button>
        {state !== "ready" && (
          <span className={statusColor(label)} data-testid={"review-" + state}>
            {t("review.v1." + label)}
          </span>
        )}
        {!sources.isError && hasBitWidthMismatch(current) && (
          <span className="text-amber-800 dark:text-amber-200">{t("review.v1.bitWidthMismatch")}</span>
        )}
        {!sources.isFetching &&
          (sources.isError || !source ? (
            <span data-testid="review-missing">{t("review.v1.missing")}</span>
          ) : !readerPage ? (
            <span data-testid="review-unmapped">{t("review.v1.unmapped")}</span>
          ) : null)}
        {preview && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="review-show-page"
            aria-expanded={fullPage}
            onClick={() => {
              setExpanded(false);
              setFullPage((v) => !v);
            }}
          >
            {t("review.v1.viewPage")}
          </Button>
        )}
        {imageId && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="review-show-image"
            aria-expanded={expanded}
            onClick={() => {
              setFullPage(false);
              setExpanded((v) => !v);
            }}
          >
            {t("review.v1.view")}
            {images.length > 1 ? " · " + images.length : ""}
          </Button>
        )}
        {expanded && images.length > 1 && (
          <>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={!position}
              onClick={() => setPosition(position - 1)}
            >
              {t("review.v1.prevImage")}
            </Button>
            <span aria-live="polite">
              {position + 1} / {images.length}
            </span>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={position + 1 === images.length}
              onClick={() => setPosition(position + 1)}
            >
              {t("review.v1.nextImage")}
            </Button>
          </>
        )}
      </div>
      {preview && fullPage && (
        <ReviewPagePreview materialId={materialId} page={page} count={source.pageCount} name={name} />
      )}
      {expanded && imageId && (
        <ReviewFigures
          key={imageId}
          owner={review.artifactId}
          materialId={materialId}
          revision={revision}
          images={[imageId]}
          name={name}
          page={page}
          pdfPageCount={preview ? source.pageCount : undefined}
        />
      )}
    </div>
  );
}

const notices = ["partial", "unreadable", "readCheck", "vectorRead"] as const;

function statusColor(label: string) {
  return label === "vectorRead" ? "text-muted-foreground" : "text-amber-800 dark:text-amber-200";
}

export function ReviewCoverage({ review }: { review?: ReviewContext }) {
  const { t } = useTranslation();
  useLayoutEffect(() => review?.restoreScroll?.(), [review]);
  const { generation, restoring } = useStore(materialImportQueue(useQueryClient()).workspace);
  const revisions = new Map(review?.meta.parts.map(({ range }) => [range.materialId, range.revision]));
  const ids = [...revisions.keys()];
  // Observe the same source records as the citation links. Don't open files
  // just to populate a collapsed summary or an off-screen guide.
  const sources = useQueries({
    queries: ids.map((id) => ({ ...sourceOptions(generation, id), enabled: false })),
  });
  if (!review) return null;
  const { refs } = review.meta;
  const pages = new Map(ids.map((id, index) => {
    const query = sources[index];
    const match = restoring || query.isError ? undefined : query.data?.find(
      (row) => row.materialId === id && row.revision === revisions.get(id),
    );
    return [id, match?.pages];
  }));
  const coverage = review.meta.coverage.map((p) => p.state !== "partial" ? p : {
    ...p,
    state: partialLabel(pages.get(p.materialId)?.[p.page - 1]),
  } as const);
  const gaps = { partial: 0, unreadable: 0, readCheck: 0, vectorRead: 0, complete: 0 };
  for (const row of coverage) gaps[row.state]++;
  return (
    <details data-testid="review-coverage" className="mb-3 rounded-lg border px-3 py-2 text-xs">
      <summary className="cursor-pointer font-medium">
        {t("review.v1.coverage")} · {coverage.length - gaps.unreadable}/{coverage.length}
        {notices.map(
          (state) =>
            gaps[state] > 0 && (
              <span key={state} className={statusColor(state)}>
                {" · "}
                {state === "vectorRead" || state === "readCheck"
                  ? t(state === "vectorRead" ? "review.v1.vectorCount" : "review.v1.readCheckCount", { n: gaps[state] })
                  : t("review.v1." + state) + " " + gaps[state]}
              </span>
            ),
        )}
      </summary>
      {ids.map((id) => {
        const entries = coverage.filter((p) => p.materialId === id);
        return (
          <div key={id} data-testid={"review-coverage-" + id} className="mt-2 space-y-1">
            <div>
              {refs.find((ref) => ref.materialId === id)?.materialTitle ?? id} ·{" "}
              {pageRanges(entries.map((e) => e.page))}
            </div>
            {notices.map((state) => {
              const pages = entries.filter((e) => e.state === state).map((e) => e.page);
              return (
                pages.length > 0 && (
                  <p key={state} className={statusColor(state)}>
                    {t("review.v1." + state)} · {pageRanges(pages)}
                  </p>
                )
              );
            })}
          </div>
        );
      })}
    </details>
  );
}
