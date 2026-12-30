import { TranscriptCheck } from "./TranscriptCheck";
import { ReviewFigures } from "./ReviewFigures";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useLayoutEffect, useRef, useState } from "react";
import { useIsMutating, useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { api } from "@/lib/ipc";
import { hasBitWidthMismatch, outlineChapters, pageRanges, partialLabel } from "./selection";
import { ReviewPagePreview } from "./ReviewPagePreview";
import { useErrorText } from "@/lib/errors";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { invalidateAfterMaterialOrCourseMutation } from "@/lib/learningCacheSync";
import {
  blockedPreparationTarget,
  type ApplyResult,
  type PrepareQuote,
  type PrepareReq,
  type SourceSummary,
} from "@/lib/reviewIpc";
import { configuration, usePlanTarget, useReviewModels } from "./useReviewQuote";

// The lock belongs to the workspace. Leaving the editor while an apply is
// outstanding must not enable reindex or another apply in the reader.
export function useSourceBusy() {
  const workspace = materialImportQueue(useQueryClient()).workspace;
  const { generation, restoring } = useStore(workspace);
  const writes = useIsMutating({ mutationKey: ["reviewSourceWrite", generation] });
  return restoring || writes > 0;
}

export function useSourceWrite<V, T>(mutationFn: (input: V) => Promise<T>, includeUsage = false) {
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const { generation } = useStore(workspace);
  const mutationKey = ["reviewSourceWrite", generation];
  const active = () =>
    !workspace.getState().restoring && workspace.getState().generation === generation;
  const mutation = useMutation({
    mutationKey,
    mutationFn: (input: V) => mutationFn(input),
    retry: false,
    onSettled: async () => {
      if (!active()) return;
      if (includeUsage) await invalidateAfterMaterialOrCourseMutation(qc, { includeUsage: true });
      else await invalidateAfterMaterialOrCourseMutation(qc);
    },
  });
  return {
    ...mutation,
    run(input: V) {
      if (active() && !qc.isMutating({ mutationKey })) mutation.mutate(input);
    },
  };
}

type PreviewMode = "page" | "layers" | "transcript";
type Target = { materialId: string; page: number | null };
const keyOf = ({ materialId, page }: Target) => JSON.stringify([materialId, page]);
function hasFullPage(warnings: string[]) {
  return warnings.includes("page_render") || warnings.includes("pdf_page_render");
}
function selectable(row: SourceSummary) {
  // The preview endpoint exposes embedded originals only. A scanned page
  // may still have a full-page recognition input without any preview IDs.
  return row.pages.filter(
    (p) => p.state !== "hidden" && (p.imageIds.length > 0 || hasFullPage(p.warnings)),
  );
}
type SourcePage = SourceSummary["pages"][number];
function viewable(p: SourcePage) {
  return p.page === p.readerPage && hasFullPage(p.warnings);
}
function pending(p: SourcePage) {
  return p.state === "partial" && !p.recognized;
}
function hasOutline(row: SourceSummary) {
  return row.pages.some((p) => p.state !== "hidden");
}

// Accept copied and typed page lists, including Chinese separators. Check the
// bounds against the actual source before iterating any user-entered range.
function selectedPages(text: string, available: Set<number>) {
  const result = new Set<number>();
  if (!text.trim()) return result;
  for (const part of text.normalize("NFKC").split(/[,、;]/)) {
    const match = /^(\d+)(?:\s*[-–—~至]\s*(\d+))?$/.exec(part.trim());
    if (!match) return null;
    const from = Number(match[1]);
    const to = Number(match[2] ?? match[1]);
    if (!available.has(from) || !available.has(to) || from > to || to - from >= available.size)
      return null;
    for (let page = from; page <= to; page++) {
      if (!available.has(page)) return null;
      result.add(page);
    }
  }
  return result;
}

export function PrepareSelection({
  rows,
  onClose,
  onOpenPage,
  onEditingChange,
  disabled = false,
}: {
  rows: SourceSummary[];
  onClose: () => void;
  onOpenPage?: (page: number) => void;
  onEditingChange?: (editing: boolean) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const models = useReviewModels();
  const onPlan = usePlanTarget();
  const busy = useSourceBusy();
  const [selected, setSelected] = useState(new Set<string>());
  const [detail, setDetail] = useState(false);
  const [expanded, setExpanded] = useState<string>();
  const [edits, setEdits] = useState(new Map<string, string>());
  const panel = useRef<HTMLElement>(null);
  const [slide, setSlide] = useState<{
    id: string;
    revision: string;
    page: number;
    view: PreviewMode;
  }>();
  const correction = useSourceWrite(api.reviewTranscriptSave);
  const [draft, setDraft] = useState<string>();
  const editing = draft !== undefined;
  useLayoutEffect(() => {
    if (!editing || !onEditingChange) return;
    onEditingChange(true);
    return () => onEditingChange(false);
  }, [editing, onEditingChange]);
  const [results, setResults] = useState<ApplyResult["items"]>([]);
  const files = rows.filter((row) => row.revision && row.pageCount);
  const outlines = files
    .filter(hasOutline)
    .map(({ materialId }) => keyOf({ materialId, page: null }));
  const pages = files.flatMap((row) =>
    selectable(row).map(({ page }) => keyOf({ materialId: row.materialId, page })),
  );
  const unreadable = files.flatMap((row) =>
    selectable(row)
      .filter((p) => p.state === "unreadable")
      .map(({ page }) => keyOf({ materialId: row.materialId, page })),
  );
  const unchecked = files.flatMap((row) =>
    selectable(row).filter(pending).map(({ page }) => keyOf({ materialId: row.materialId, page })),
  );
  const priority = files.flatMap((row) =>
    selectable(row).filter((p) => pending(p) && partialLabel(p) === "partial")
      .map(({ page }) => keyOf({ materialId: row.materialId, page })),
  );
  const repeated = files.reduce((n, row) =>
    n + selectable(row).filter((p) => p.recognized && selected.has(keyOf({ materialId: row.materialId, page: p.page }))).length,
  0);
  const corrected = files.reduce((n, row) =>
    n + selectable(row).filter((p) => p.warnings.includes("recognition_edited") &&
      selected.has(keyOf({ materialId: row.materialId, page: p.page }))).length, 0);
  const vectors = unchecked.length - priority.length;
  const layers = slide?.view === "layers";
  const transcript = slide?.view === "transcript";
  const original = slide?.view === "page";
  const current = files.find((row) =>
    (!original || row.pdfPreview) && row.materialId === slide?.id && row.revision === slide.revision,
  );
  const slides = current ? selectable(current).filter((p) => {
    if (transcript) return p.recognized;
    if (layers) return p.imageIds.length > 0;
    return viewable(p);
  }) : [];
  const index = slides.findIndex((p) => p.page === slide?.page);
  const active = slides[index];
  const checks = transcript ? slides.filter((p) => p.state === "partial") : [];
  const nextCheck = checks.find((p) => p.page > (active?.page ?? 0)) ?? checks[0];
  useLayoutEffect(() => {
    if (slide) panel.current?.scrollIntoView?.({ block: "nearest" });
  }, [slide]);
  function openSlide(row: SourceSummary, page: number, view: PreviewMode = "page") {
    if (editing) return;
    correction.reset();
    setSlide({ id: row.materialId, revision: row.revision, page, view });
  }
  function describePage(p: SourcePage) {
    if (p.state === "partial") return t("review.v1." + partialLabel(p));
    const state = p.state === "ready" ? "" : t("review.v1." + p.state);
    return [p.recognized && t("review.v1.alreadyRead"), state].filter(Boolean).join(" · ");
  }
  const invalid = new Set<string>();
  for (const row of files) {
    const edit = edits.get(row.materialId);
    if (edit !== undefined && !selectedPages(edit, new Set(selectable(row).map((p) => p.page))))
      invalid.add(row.materialId);
  }
  function editPages(materialId: string, eligible: SourceSummary["pages"], edit: string) {
    reset();
    apply.reset();
    setEdits(new Map(edits).set(materialId, edit));
    const pages = selectedPages(edit, new Set(eligible.map((p) => p.page)));
    const next = new Set(selected);
    for (const { page } of eligible) {
      const key = keyOf({ materialId, page });
      if (pages?.has(page)) next.add(key);
      else next.delete(key);
    }
    setSelected(next);
  }
  const detailTargets = new Map(files.filter(row => row.pdfPreview).map(row => [
    row.materialId, selectable(row).filter(p => viewable(p) &&
      selected.has(keyOf({ materialId: row.materialId, page: p.page }))).map(p => p.page),
  ]));
  const detailCount = [...detailTargets.values()].reduce((n, pages) => n + pages.length, 0);
  const request = {
    items: files
      .map((row) => {
        const { materialId, revision } = row;
        const detailPages = detailTargets.get(materialId);
        return {
          materialId,
          revision,
          ...(detail && detailPages?.length && { detailPages }),
          outline: hasOutline(row) && selected.has(keyOf({ materialId, page: null })),
          pages: selectable(row)
            .map((p) => p.page)
            .filter((page) => selected.has(keyOf({ materialId, page }))),
        };
      })
      .filter((item) => item.outline || item.pages.length),
  };
  const versions = JSON.stringify(files.map((row) => [row.materialId, row.revision]));
  const {
    mutate: estimate,
    reset,
    error,
    data,
    isPending,
  } = useMutation({
    mutationFn: (input: PrepareReq) => api.reviewPrepareEstimate(input),
    retry: false,
    onError: (err) => {
      if (typeof err === "object" && err && "code" in err && err.code === "review_source_stale")
        void qc.invalidateQueries({ queryKey: ["reviewSourceList"] });
    },
  });
  const apply = useSourceWrite(async (quote: PrepareQuote) => {
    const { quoteId, digest } = quote;
    const receipt = await api.reviewPrepareApply({ quoteId, digest });
    const expected = new Set(quote.lines.map(keyOf));
    if (receipt.items.some((item) => !expected.delete(keyOf(item))) || expected.size)
      throw { code: "review_output_invalid", message: "" };
    return receipt;
  }, true);
  // Detach the observer from the previous estimate. A late reply cannot
  // re-arm confirmation even after the exact same selection is restored.
  useLayoutEffect(() => reset(), [reset, versions, models, busy, disabled]);
  useLayoutEffect(() => setDetail(false), [selected, versions]);
  useLayoutEffect(() => {
    setEdits(new Map());
    setSlide(undefined);
    setDraft(undefined);
    setResults([]);
  }, [versions]);
  useLayoutEffect(() => {
    if (correction.data) {
      setDraft(undefined);
      setSlide(undefined);
    }
  }, [correction.data]);
  const receipt = apply.data;
  useLayoutEffect(() => {
    if (!receipt) return;
    setResults(receipt.items);
    setEdits(new Map());
    setSelected(new Set(receipt.items.filter((item) => item.status === "failed").map(keyOf)));
  }, [receipt]);
  function toggle(keys: string[], checked: boolean) {
    reset();
    apply.reset();
    const next = new Set(selected);
    if (edits.size) {
      const changed = new Set(keys);
      const retained = new Map(edits);
      for (const row of files) {
        const materialId = row.materialId;
        if (
          retained.has(materialId) &&
          row.pages.some(({ page }) => changed.has(keyOf({ materialId, page })))
        )
          retained.delete(materialId);
      }
      setEdits(retained);
    }
    for (const key of keys) {
      if (checked) next.add(key);
      else next.delete(key);
    }
    setSelected(next);
  }
  function choice(id: string, keys: string[], label: string) {
    return (
      <label className="inline-flex items-center gap-1.5">
        <input
          type="checkbox"
          data-testid={"review-prepare-" + id}
          disabled={!keys.length}
          checked={!!keys.length && keys.every((k) => selected.has(k))}
          onChange={(e) => toggle(keys, e.target.checked)}
        />
        {label}
      </label>
    );
  }
  const targetName = ({ materialId, page }: Target) =>
    (rows.find((row) => row.materialId === materialId)?.title ?? materialId) +
    " · " +
    (page === null ? t("review.v1.outline") : t("review.v1.page", { n: page }));
  const blocked = blockedPreparationTarget(error, request);
  const subscription = (line: PrepareQuote["lines"][number]) =>
    line.costCny === null && line.targets.length > 0 && line.targets.every(onPlan);
  const unknown = data?.lines.some(line => line.costCny === null && !subscription(line));
  const subtotal = data?.lines.reduce((sum, line) => sum + (line.costCny ?? 0), 0) ?? 0;
  const retry =
    results.some((item) => item.status === "failed") &&
    results.filter((item) => item.status === "failed").length === selected.size &&
    results.every((item) => selected.has(keyOf(item)) === (item.status === "failed"));
  return (
    <fieldset
      data-review-prepare=""
      disabled={disabled || busy || apply.isPending}
      className="w-full min-w-0 space-y-2 rounded-xl border p-3 text-xs"
    >
      <legend className="px-1 text-sm font-medium">{t("review.v1.prepare")}</legend>
      <p className="text-muted-foreground">{t("review.v1.prepareHint")}</p>
      <div className="flex flex-wrap gap-3">
        {choice("all-outlines", outlines, t("review.v1.allOutlines"))}
        {unreadable.length > 0 &&
          choice("unreadable", unreadable, t("review.v1.unreadableOnly", { n: unreadable.length }))}
        {priority.length > 0 && priority.length < unchecked.length &&
          choice("priority", priority, t("review.v1.pickPriority", { n: priority.length }))}
        {unchecked.length > 0 &&
          choice("pending", unchecked, vectors
            ? t("review.v1.pickWithVectors", { n: unchecked.length, vectors })
            : t("review.v1.pickPending", { n: unchecked.length }))}
        {choice("all-pages", pages, t("review.v1.allPages"))}
        <span className="font-medium" data-testid="review-prepare-count">
          {t("review.v1.selectedPages", {
            n: request.items.reduce((n, item) => n + item.pages.length, 0),
          })}
        </span>
      </div>
      {detailCount > 0 && (
        <label className="flex items-start gap-2 rounded-md bg-muted/40 p-2">
          <input type="checkbox" data-testid="review-prepare-detail" className="mt-0.5"
            disabled={editing} checked={detail}
            onChange={event => {
              reset();
              apply.reset();
              setDetail(event.target.checked);
            }} />
          <span>
            <strong className="font-medium">{t("review.v1.detailPages", { n: detailCount })}</strong>
            <span className="ml-2 text-muted-foreground">{t("review.v1.detailHint")}</span>
          </span>
        </label>
      )}
      {repeated > 0 && (
        <p role="status" data-testid="review-prepare-repeat" className="text-amber-800 dark:text-amber-200">
          {t("review.v1.repeatRead", { n: repeated })}
        </p>
      )}
      {corrected > 0 && (
        <p className="text-amber-800 dark:text-amber-200" data-testid="review-prepare-edited">
          {t("review.v1.transcriptRepeat", { n: corrected })}
        </p>
      )}
      <fieldset disabled={editing} className="max-h-64 min-w-0 space-y-2 overflow-auto">
        {files.map((row) => {
          const id = row.materialId;
          const hidden = row.pages.filter((p) => p.state === "hidden").length;
          const eligible = selectable(row);
          const compact = eligible.length > 8;
          const chosen = request.items.find((item) => item.materialId === id)?.pages ?? [];
          const missing = row.pageCount - hidden - eligible.length;
          const received = eligible.filter((p) => p.recognized).map((p) => p.page);
          const bitWarnings = eligible.filter(hasBitWidthMismatch);
          const incomplete = eligible.filter((p) => p.recognized && p.state === "partial").map((p) => p.page);
          const firstRead = received.find((page) => chosen.includes(page)) ??
            bitWarnings[0]?.page ?? incomplete[0] ?? received[0];
          const available = row.pdfPreview ? eligible.filter(viewable) : [];
          const initial = available.find((p) => chosen.includes(p.page)) ??
            available.find(hasBitWidthMismatch) ?? available.find(pending) ?? available[0];
          return (
            <div key={id} className="space-y-1 rounded-md bg-muted/30 p-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="break-words font-medium">
                  {row.title} · 1–{row.pageCount}
                </span>
                {hasOutline(row) &&
                  choice(
                    "outline-" + id,
                    [keyOf({ materialId: id, page: null })],
                    t("review.v1.outline"),
                  )}
                {initial && (
                  <button type="button" className="text-primary hover:underline"
                    data-testid={"review-prepare-pdf-" + id}
                    aria-expanded={original && current === row}
                    onClick={() => original && current === row ? setSlide(undefined) : openSlide(row, initial.page)}>
                    {t("review.v1.viewPage")}
                  </button>
                )}
              </div>
              {received.length > 0 && (
                <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <span className="break-words text-muted-foreground" data-testid={"review-prepare-received-" + id}>
                    {t("review.v1.pagesRead", { pages: pageRanges(received) })}
                  </span>
                  {incomplete.length > 0 && (
                    <span className="break-words text-amber-800 dark:text-amber-200"
                      data-testid={"review-prepare-check-" + id}>
                      {t("review.v1.readCheck")} · {pageRanges(incomplete)}
                    </span>
                  )}
                  <button type="button" className="font-medium text-primary hover:underline"
                    data-testid={"review-prepare-transcript-" + id} aria-expanded={transcript && current === row}
                    onClick={() => transcript && current === row ? setSlide(undefined) :
                      openSlide(row, firstRead, "transcript")}>
                    {t("review.v1.transcript")}
                  </button>
                </div>
              )}
              {bitWarnings.length > 0 && (
                <p className="break-words text-amber-800 dark:text-amber-200"
                  data-testid={"review-prepare-bits-" + id}>
                  {t("review.v1.bitWidthMismatch")} · {pageRanges(bitWarnings.map((p) => p.page))}
                </p>
              )}
              {onOpenPage &&
                outlineChapters(row).map((chapter) => {
                  const page = row.pages[chapter.startPage - 1]?.readerPage;
                  return (
                    <button
                      type="button"
                      key={chapter.id}
                      className="block text-left text-primary hover:underline disabled:text-muted-foreground"
                      disabled={!page}
                      onClick={() => page && onOpenPage(page)}
                    >
                      <DocExcerpt text={chapter.title} /> · {chapter.startPage}–{chapter.endPage}
                      {!page && " · " + t("review.v1.unmapped")}
                    </button>
                  );
                })}
              <div className="flex flex-wrap gap-2 text-muted-foreground">
                {hidden > 0 && (
                  <span>
                    {t("review.v1.hidden")} · {hidden}
                  </span>
                )}
                {missing > 0 && (
                  <span>
                    {t("review.v1.noImages")} · {missing}
                  </span>
                )}
              </div>
              {compact && (
                <div className="space-y-1.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <label className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                      {t("review.v1.pages")}
                      <input
                        className="h-8 min-w-28 flex-1 rounded-md border bg-background px-2 text-sm aria-invalid:border-destructive"
                        aria-label={row.title + " · " + t("review.v1.pages")}
                        data-testid={"review-prepare-ranges-" + id}
                        aria-invalid={invalid.has(id)}
                        maxLength={4096}
                        placeholder={t("review.v1.enterPages")}
                        value={edits.get(id) ?? pageRanges(chosen)}
                        onChange={(e) => editPages(id, eligible, e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") e.preventDefault();
                        }}
                      />
                    </label>
                    <button
                      type="button"
                      data-testid={"review-prepare-show-" + id}
                      className="text-primary hover:underline"
                      aria-expanded={expanded === id}
                      onClick={() => {
                        if (layers) setSlide(undefined);
                        setExpanded(expanded === id ? undefined : id);
                      }}
                    >
                      {t(expanded === id ? "review.v1.collapsePages" : "review.v1.showPages")}
                    </button>
                  </div>
                  <p className="break-words text-muted-foreground">
                    {t("review.v1.availablePages", {
                      pages: pageRanges(eligible.map((p) => p.page)),
                    })}
                  </p>
                  {invalid.has(id) && (
                    <p role="alert" className="text-destructive">
                      {t("review.v1.checkPages")}
                    </p>
                  )}
                </div>
              )}
              {eligible.length > 0 && (!compact || expanded === id) && (
                <div className="flex flex-wrap items-center gap-2">
                  <span>{t("review.v1.pages")}</span>
                  {eligible.map((p) => {
                    const { page, imageIds, warnings } = p;
                    const key = keyOf({ materialId: id, page });
                    const rendered = hasFullPage(warnings);
                    return (
                      <div key={page} className="flex flex-wrap items-center gap-1">
                        {choice(
                          "page-" + id + "-" + page,
                          [key],
                          [t("review.v1.page", { n: page }), describePage(p)].filter(Boolean).join(" · "),
                        )}
                        <span
                          className="text-muted-foreground"
                          data-testid={
                            "review-prepare-" +
                            (rendered ? "render" : "figures") +
                            "-" +
                            id +
                            "-" +
                            page
                          }
                        >
                          {rendered ? t("review.v1.pageRender") : t("review.v1.figuresOnly")}
                        </span>
                        {row.pdfPreview && viewable(p) && (
                          <button type="button" className="px-1 text-primary hover:underline"
                            data-testid={"review-prepare-pdf-" + id + "-" + page}
                            aria-expanded={original && current === row && active?.page === page}
                            onClick={() => original && current === row && active?.page === page
                              ? setSlide(undefined) : openSlide(row, page)}>
                            {t("review.v1.viewPage")}
                          </button>
                        )}
                        {imageIds.length > 0 && (
                          <button
                            type="button"
                            className="px-1 text-primary hover:underline"
                            data-testid={"review-prepare-preview-" + id + "-" + page}
                            aria-expanded={layers && current === row && active?.page === page}
                            onClick={() => layers && current === row && active?.page === page
                              ? setSlide(undefined) : openSlide(row, page, "layers")}
                          >
                            {t("review.v1.preview")} ({imageIds.length})
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </fieldset>
      {/* Keep the original page and layer previews outside the short page list. */}
      {correction.data && (
        <p role="status" data-testid="review-transcript-saved">
          {targetName(correction.data)} · {t("review.v1.transcriptSaved")}
        </p>
      )}
      {slide && current && active && (
        <section ref={panel} className="min-w-0 space-y-2 rounded-lg border p-2"
          data-compare-transcript={transcript ? "" : undefined}
          data-testid={"review-prepare-" + (original ? "pdf" : slide.view)}>
          <div className="flex flex-wrap items-center gap-2">
            <span aria-live="polite" className="break-words font-medium">
              {[targetName({ materialId: current.materialId, page: active.page }), describePage(active)]
                .filter(Boolean).join(" · ")}
            </span>
            {!transcript && active.recognized && (
              <Button type="button" size="sm" variant="outline" data-testid="review-prepare-compare"
                onClick={() => openSlide(current, active.page, "transcript")}>
                {t("review.v1.transcript")}
              </Button>
            )}
            {transcript && slides.length > 1 && (
              <select aria-label={t("review.v1.transcriptPage")} data-testid="review-transcript-page"
                disabled={editing} value={active.page} className="h-8 max-w-full rounded-md border bg-background px-1"
                onChange={(e) => openSlide(current, Number(e.target.value), "transcript")}>
                {slides.map((p) => (
                  <option key={p.page} value={p.page}>
                    {t("review.v1.page", { n: p.page })}
                    {p.state === "partial" ? " · " + t("review.v1.readCheck") : ""}
                  </option>
                ))}
              </select>
            )}
            {nextCheck && nextCheck.page !== active.page && (
              <Button type="button" size="sm" variant="outline" disabled={editing}
                data-testid="review-transcript-next-check"
                onClick={() => openSlide(current, nextCheck.page, "transcript")}>
                {t("review.v1.transcriptNextCheck", { n: nextCheck.page })}
              </Button>
            )}
            {layers && current.pdfPreview && viewable(active) && (
              <Button type="button" size="sm" variant="outline" data-testid="review-prepare-original"
                onClick={() => openSlide(current, active.page)}>
                {t("review.v1.viewPage")}
              </Button>
            )}
            <Button type="button" size="sm" variant="ghost" disabled={editing || index === 0}
              onClick={() => openSlide(current, slides[index - 1].page, slide.view)}>
              {t("reader.prevPage")}
            </Button>
            <Button type="button" size="sm" variant="ghost" disabled={editing || index + 1 >= slides.length}
              data-testid="review-prepare-preview-next"
              onClick={() => openSlide(current, slides[index + 1].page, slide.view)}>
              {t("reader.nextPage")}
            </Button>
            <Button type="button" size="sm" variant="ghost" disabled={editing} onClick={() => setSlide(undefined)}>
              {t("common.close")}
            </Button>
          </div>
          <div className={transcript ? "grid min-w-0 grid-cols-[repeat(auto-fit,minmax(min(100%,21rem),1fr))] gap-2" : undefined}>
            {layers || (transcript && !(current.pdfPreview && viewable(active))) ? (
              <ReviewFigures
                key={JSON.stringify([current.materialId, current.revision, active.page])}
                owner="prepare"
                materialId={current.materialId}
                revision={current.revision}
                images={active.imageIds}
                name={targetName({ materialId: current.materialId, page: active.page })}
                page={active.page}
                pdfPageCount={current.pdfPreview && viewable(active) ? current.pageCount : undefined}
              />
            ) : (
              <ReviewPagePreview
                key={JSON.stringify([current.materialId, current.revision])}
                materialId={current.materialId} page={active.page} count={current.pageCount}
                name={targetName({ materialId: current.materialId, page: active.page })}
              />
            )}
            {transcript && (
              <TranscriptCheck
                key={JSON.stringify(["transcript", current.materialId, current.revision, active.page])}
                req={{ materialId: current.materialId, revision: current.revision, page: active.page }}
                draft={draft}
                error={correction.error}
                onEdit={(value) => {
                  correction.reset();
                  reset();
                  setDraft(value);
                }}
                onSave={(text) => correction.run({
                  req: { materialId: current.materialId, revision: current.revision, page: active.page },
                  text,
                })}
              />
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {choice("preview-select", [keyOf({ materialId: current.materialId, page: active.page })],
              t("review.v1.choosePreview"))}
            <span className="text-muted-foreground">{t("review.v1.previewOnly")}</span>
          </div>
        </section>
      )}
      {!!results.length && (
        <div role="status" className="max-h-40 space-y-1 overflow-auto">
          {results.map((item) => {
            const row = item.status === "done" && item.page !== null
              ? files.find((f) => f.materialId === item.materialId) : undefined;
            const page = row?.pages.find((p) => p.page === item.page && p.recognized && p.state === "partial");
            return (
              <p key={keyOf(item)} data-testid={"review-prepare-" + item.status}>
                {targetName(item)} · {t("review.v1." + (page ? "transcriptPartial" : item.status))}
                {item.code && " · " + errorText({ code: item.code, message: "" })}
                {row && page && (
                  <Button type="button" size="sm" variant="outline" disabled={editing} className="ms-2"
                    data-testid={"review-prepare-check-" + row.materialId + "-" + page.page}
                    onClick={() => openSlide(row, page.page, "transcript")}>
                    {t("review.v1.transcriptNextCheck", { n: page.page })}
                  </Button>
                )}
              </p>
            );
          })}
        </div>
      )}
      {(error || apply.error) && (
        <p role="alert" className="text-destructive" data-testid="review-prepare-error">
          {errorText(error || apply.error)}
          {blocked && " · " + targetName(blocked)}
        </p>
      )}
      {data && (
        <div className="max-h-56 space-y-1 overflow-auto break-words">
          {data.lines.map((line) => (
            <div
              key={keyOf(line)}
              className="flex flex-wrap gap-2"
              data-testid="review-prepare-line"
            >
              <span>{targetName(line)}</span>
              {line.detail && <span data-testid="review-prepare-detail-line" className="font-medium">
                {t("review.v1.detailLine")}
              </span>}
              {!line.targets.length &&
                line.promptTokens === 0 &&
                line.completionTokens === 0 &&
                line.costCny === 0 && (
                  <span data-testid="review-prepare-recovered">{t("review.v1.recovered")}</span>
                )}
              <span>
                {t("generate.estimateTokens", {
                  prompt: line.promptTokens,
                  completion: line.completionTokens,
                })}
              </span>
              {subscription(line) ? null : line.costCny === null ? (
                <span data-testid="review-prepare-unknown">{t("review.v1.unknown")}</span>
              ) : (
                <span>
                  {t("generate.estimateCostCny", { cost: "¥" + line.costCny.toFixed(4) })}
                </span>
              )}
              {line.targets.map((target) => (
                <span key={JSON.stringify(target)}>
                  {onPlan(target) ? t("review.v1.subscription") : target.providerId} / {target.modelId}
                </span>
              ))}
            </div>
          ))}
          {data.lines.some(subscription) && (
            <p className="text-muted-foreground" data-testid="review-prepare-subscription">
              {t("review.v1.subscriptionUsage")}
            </p>
          )}
          {unknown && (
            <p className="text-amber-800 dark:text-amber-200">{t("review.v1.unknownPrice")}</p>
          )}
          {(subtotal > 0 || data.lines.every(line => line.costCny !== null)) && (
            <p className="font-medium">{t("review.v1.subtotal", { cost: "¥" + subtotal.toFixed(4) })}</p>
          )}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {busy || apply.isPending ? (
          <span role="status">{t("review.v1.working")}</span>
        ) : data ? (
          <Button
            type="button"
            size="sm"
            disabled={editing}
            data-testid="review-prepare-apply"
            onClick={() => {
              reset();
              if (models !== configuration(qc)) return;
              setResults([]);
              setSelected(new Set());
              apply.run(data);
            }}
          >
            {t("review.v1.apply")}
          </Button>
        ) : (
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-testid="review-prepare-estimate"
            disabled={editing || isPending || !request.items.length || invalid.size > 0}
            onClick={() => {
              apply.reset();
              estimate(request);
            }}
          >
            {isPending
              ? t("generate.estimatingCost")
              : retry
                ? t("review.v1.retryFailed")
                : t("review.v1.estimate")}
          </Button>
        )}
        <Button
          type="button"
          size="sm"
          variant="ghost"
          disabled={editing}
          data-testid="review-prepare-skip"
          onClick={onClose}
        >
          {t("review.v1.skip")}
        </Button>
      </div>
    </fieldset>
  );
}
