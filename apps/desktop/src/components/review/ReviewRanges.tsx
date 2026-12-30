import { useEffect, useState, useCallback } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { PrepareSelection, useSourceWrite } from "./PrepareSelection";
import { ReviewSourceRepair } from "./ReviewSourceRepair";
import { api, type Material } from "@/lib/ipc";
import type { ReviewPart, ReviewStyle, SourceRange, SourceSummary } from "@/lib/reviewIpc";
import {
  addMissing,
  covered,
  intersection,
  orderParts,
  outlineChapters,
  pageRanges,
  partialLabel,
  readable,
  replaceRange,
  restyleSelected,
  styles,
  whole,
} from "./selection";

// Only page ranges and styles survive closing the editor. A restored workspace
// uses a different generation even when all course and material IDs coincide.
type Selection = { entry: ReviewStyle; defaultStyle: ReviewStyle; parts: ReviewPart[]; repaired?: string[] };
const sessions = new WeakMap<QueryClient, Map<string, Selection>>();

export function useReviewSources(generation: number, materialIds: string[]) {
  return useQuery({
    queryKey: ["reviewSourceList", generation, materialIds],
    queryFn: () => api.reviewSourceList({ materialIds }),
    enabled: materialIds.length > 0,
    retry: false,
  });
}

export function useReviewRanges(
  materials: Material[],
  session: string,
  generation: number,
  entry: ReviewStyle = "layered",
) {
  const qc = useQueryClient();
  const readyMaterials = materials.filter((m) => m.parseStatus === "ready");
  const materialIds = readyMaterials.map((m) => m.id);
  const sources = useReviewSources(generation, materialIds);
  const rows = readyMaterials.flatMap(
    (m) => sources.data?.find((row) => row.materialId === m.id) ?? [],
  );
  const available = rows.filter((row) => row.revision && row.pageCount > 0 && readable(row) > 0);
  const skipped = materials.filter((m) => !available.some((row) => row.materialId === m.id));
  const [saved, setSaved] = useState(() => {
    const previous = sessions.get(qc)?.get(session);
    if (!previous || previous.entry === entry) return previous;
    return {
      entry,
      defaultStyle: entry,
      parts: orderParts(
        previous.parts.map((p) => ({ ...p, style: entry })),
        materialIds,
      ),
    };
  });
  const defaultStyle = saved?.defaultStyle ?? entry;
  const all = available.map((row) => ({ range: whole(row), style: defaultStyle }));
  const [editing, setEditing] = useState(false);
  const [correcting, setCorrecting] = useState(false);
  const [consent, setConsent] = useState("");
  const current = saved?.parts ?? all;
  const removed = current.filter((p) => !materials.some((m) => m.id === p.range.materialId));
  const changed = available.filter((row) =>
    current.some(
      ({ range }) =>
        range.materialId === row.materialId &&
        (range.revision !== row.revision || range.endPage > row.pageCount),
    ),
  );
  const parts = orderParts(
    current.filter(({ range }) =>
      available.some(
        (row) =>
          row.materialId === range.materialId &&
          row.revision === range.revision &&
          range.endPage <= row.pageCount,
      ),
    ),
    materialIds,
  );
  const count = parts.reduce(
    (sum, p) =>
      sum + readable(available.find((row) => row.materialId === p.range.materialId)!, p.range),
    0,
  );
  const partial = skipped.length > 0 || removed.length > 0;
  const signature = JSON.stringify([
    skipped.map((m) => [m.id, m.parseStatus]),
    removed,
    available.map((row) => [row.materialId, row.revision]),
  ]);
  const [invalidRows, setInvalidRows] = useState<Record<string, string>>({});
  const valid = Boolean(
    sources.isSuccess &&
      !sources.isFetching &&
      count &&
      !available.some((row) => invalidRows[row.materialId] === row.revision) &&
      !changed.length &&
      (!partial || consent === signature),
  );
  const full = all.every((p) => covered(parts, p.range));
  const save = useCallback(
    (parts: ReviewPart[], style = defaultStyle) => {
      const next = { entry, defaultStyle: style, parts };
      let entries = sessions.get(qc);
      if (!entries) sessions.set(qc, (entries = new Map()));
      entries.set(session, next);
      setSaved(next);
    },
    [session, qc, entry, defaultStyle],
  );
  // Freeze a preview while open. Only persist actual edits across sessions,
  // so closing a preview before preparing outlines cannot strand the next
  // full-course preview on the previous revisions.
  useEffect(() => {
    if (!sources.isSuccess || sources.isFetching || !all.length) return;
    if (!saved) {
      setSaved({ entry, defaultStyle, parts: all });
    } else if (saved.repaired) {
      // Extend only an untouched full-course preview, never swap the
      // revisions of files already selected or add unrelated new imports.
      const added = all.filter(({ range }) => saved.repaired?.includes(range.materialId) &&
        !saved.parts.some((p) => p.range.materialId === range.materialId));
      if (added.length) setSaved({ entry, defaultStyle, parts: [...saved.parts, ...added] });
    }
  }, [saved, sources.isSuccess, sources.isFetching, all, entry, defaultStyle]);
  function canKeep(row: SourceSummary) {
    return current.every(
      ({ range }) => range.materialId !== row.materialId || range.endPage <= row.pageCount,
    );
  }
  function keepRanges(rows: SourceSummary[]) {
    if (!rows.every(canKeep)) return;
    const revisions = new Map(rows.map((row) => [row.materialId, row.revision]));
    save(
      current.map((p) => {
        const revision = revisions.get(p.range.materialId);
        return revision ? { ...p, range: { ...p.range, revision } } : p;
      }),
    );
  }
  function change(range: SourceRange, add: boolean, style = defaultStyle) {
    // Keep other changed files visible until each is reviewed separately.
    const keep = current.filter(
      (p) => p.range.materialId !== range.materialId || p.range.revision === range.revision,
    );
    save(
      add
        ? addMissing(keep, range, style, materialIds)
        : replaceRange(keep, range, null, materialIds),
    );
  }
  return {
    sources,
    readyMaterials,
    rows,
    available,
    skipped,
    parts,
    changed,
    current,
    defaultStyle,
    setStyle: (style: ReviewStyle) =>
      save(
        orderParts(
          current.map((p) => ({ ...p, style })),
          materialIds,
        ),
        style,
      ),
    restyle: (range: SourceRange, style: ReviewStyle) =>
      save(restyleSelected(current, range, style, materialIds)),
    keep: (row: SourceSummary) => keepRanges([row]),
    canKeepAll: changed.every(canKeep),
    keepAll: () => keepRanges(changed),
    removed,
    valid,
    partial,
    count,
    consent: consent === signature,
    agree: (yes: boolean) => setConsent(yes ? signature : ""),
    repaired: (ids: string[]) => {
      if (!consent && !sessions.get(qc)?.has(session)) {
        setSaved((previous) => previous && { ...previous, repaired: ids });
      }
    },
    correcting,
    setCorrecting,
    editing: editing || !full || partial || changed.length > 0,
    edit: () => setEditing(true),
    validate: (row: SourceSummary, invalid: boolean) =>
      setInvalidRows((prev) => ({ ...prev, [row.materialId]: invalid ? row.revision : "" })),
    selectAll: () => {
      setInvalidRows({});
      const selected = available.flatMap((row) => {
        const previous = current.filter((p) => p.range.materialId === row.materialId);
        if (changed.includes(row)) return previous;
        return addMissing(previous, whole(row), defaultStyle, materialIds);
      });
      save(selected);
      setEditing(false);
    },
    change,
    clear: () => sessions.get(qc)?.delete(session),
  };
}

type Ranges = ReturnType<typeof useReviewRanges>;
export function ReviewRanges({
  state,
  disabled,
  onNavigateAway,
}: {
  state: Ranges;
  disabled: boolean;
  onNavigateAway?: () => void;
}) {
  const { t } = useTranslation();
  const { sources, available, skipped, parts, editing, changed } = state;
  const save = useSourceWrite(api.reviewChapterSave);
  const errorText = useErrorText();
  if (!sources.isSuccess && state.readyMaterials.length) return null;
  return (
    <fieldset disabled={disabled || sources.isFetching} className="min-w-0 space-y-2 text-xs">
      <legend className="mb-2 text-sm font-medium">{t("review.v1.range")}</legend>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          variant={editing ? "outline" : "default"}
          size="sm"
          data-testid="review-scope-all-btn"
          onClick={state.selectAll}
          disabled={!available.length}
        >
          {t("review.studyGuide.scopeAll")}
        </Button>
        <Button
          type="button"
          variant={editing ? "default" : "outline"}
          size="sm"
          data-testid="review-scope-custom-btn"
          onClick={state.edit}
        >
          {t("review.studyGuide.scopeCustom")}
        </Button>
        <span className="text-muted-foreground">{t("review.v1.readable", { n: state.count })}</span>
        {state.rows.some((row) => row.pdfPreview) && (
          <ReviewPreparation state={state} disabled={disabled} />
        )}
        {changed.length > 1 && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="review-keep-all"
            disabled={!state.canKeepAll}
            onClick={state.keepAll}
          >
            {t("review.v1.keepAllRanges", { n: changed.length })}
          </Button>
        )}
      </div>
      <ReviewSourceRepair
        skipped={skipped}
        rows={state.rows}
        disabled={disabled || state.correcting || sources.isFetching}
        onRepaired={state.repaired}
        onNavigateAway={onNavigateAway}
      />
      {editing && (
        <div className="max-h-80 space-y-2 overflow-auto">
          {available.map((row) => (
            <FileRanges
              key={row.materialId + ":" + row.revision}
              row={row}
              changed={changed.includes(row)}
              previous={state.current
                .filter((p) => p.range.materialId === row.materialId)
                .map((p) => p.range)}
              keep={state.keep}
              save={save.run}
              parts={parts.filter((p) => p.range.materialId === row.materialId)}
              defaultStyle={state.defaultStyle}
              restyle={state.restyle}
              change={state.change}
              validate={state.validate}
            />
          ))}
          {state.removed.length > 0 && <p role="status">{t("review.v1.changed")}</p>}
        </div>
      )}
      {save.error && <p role="alert">{errorText(save.error)}</p>}
      {save.data && (
        <p role="status">
          {save.data.title} · {t("review.v1.chapterSaved")}
        </p>
      )}
      {state.partial && available.length > 0 && (
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            data-testid="review-use-ready"
            checked={state.consent}
            onChange={(e) => state.agree(e.target.checked)}
          />
          {t("review.v1.useReady")}
        </label>
      )}
    </fieldset>
  );
}

export function ReviewPreparation({ state, disabled }: { state: Ranges; disabled: boolean }) {
  const { t } = useTranslation();
  const [prepare, setPrepare] = useState(false);
  const { sources } = state;
  return (
    <>
      {state.rows.some((row) => row.revision) &&
        (prepare ? (
          <PrepareSelection
            rows={state.rows}
            onEditingChange={state.setCorrecting}
            disabled={disabled || sources.isFetching}
            onClose={() => setPrepare(false)}
          />
        ) : (
          <Button
            data-testid="review-prepare-open"
            data-review-prepare=""
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setPrepare(true)}
          >
            {t(state.rows.some((row) => row.pdfPreview) ? "review.v1.previewPrepare" : "review.v1.prepare")}
          </Button>
        ))}
    </>
  );
}

function FileRanges({
  row,
  parts,
  defaultStyle,
  restyle,
  changed,
  previous,
  keep,
  save,
  change,
  validate,
}: {
  row: SourceSummary;
  parts: ReviewPart[];
  defaultStyle: ReviewStyle;
  restyle: Ranges["restyle"];
  changed: boolean;
  previous: SourceRange[];
  keep: Ranges["keep"];
  save: (req: SourceRange & { title: string }) => void;
  change: Ranges["change"];
  validate: Ranges["validate"];
}) {
  const { t } = useTranslation();
  const { materialId: id, pageCount } = row;
  const [from, setFrom] = useState("1");
  const [to, setTo] = useState(String(pageCount));
  const [title, setTitle] = useState("");
  const [pendingStyle, setPendingStyle] = useState<ReviewStyle>();
  const file = whole(row);
  const range = { ...file, startPage: Number(from), endPage: Number(to) };
  function invalidBounds(start: number, end: number) {
    return (
      !Number.isInteger(start) ||
      !Number.isInteger(end) ||
      start < 1 ||
      end > pageCount ||
      start > end
    );
  }
  const invalid = invalidBounds(range.startPage, range.endPage);
  function styleFor(target: SourceRange) {
    const selected = new Set(
      parts.filter((p) => intersection(p.range, target)).map((p) => p.style),
    );
    if (selected.size > 1) return "mixed";
    return [...selected][0];
  }
  const rangeStyle = styleFor(range) ?? pendingStyle ?? defaultStyle;
  function stylePicker(testId: string, title: string, target: SourceRange) {
    const temporary = target === range;
    const selected = styleFor(target);
    const style = temporary ? rangeStyle : (selected ?? defaultStyle);
    return (
      <Select
        className="h-8 w-auto max-w-full text-xs"
        data-testid={"review-" + testId}
        aria-label={title + " · " + t("review.v1.style")}
        value={style}
        disabled={changed || (temporary ? invalid : !selected)}
        onChange={(event) => {
          const value = styles.find((s) => s === event.target.value);
          if (!value) return;
          if (selected) restyle(target, value);
          else if (temporary) setPendingStyle(value);
        }}
      >
        {style === "mixed" && (
          <option value="mixed" disabled>
            {t("review.v1.mixed")}
          </option>
        )}
        {styles.map((item) => (
          <option value={item} key={item}>
            {t("review.v1." + item)}
          </option>
        ))}
      </Select>
    );
  }
  return (
    <div className="space-y-2 rounded-lg border bg-muted/15 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex min-w-0 flex-1 items-center gap-2 font-medium">
          <input
            type="checkbox"
            checked={covered(parts, file)}
            data-testid={"review-file-" + id}
            onChange={(e) => change(file, e.target.checked)}
          />
          <span className="min-w-0 flex-1 break-words">{row.title}</span>
          <span className="text-muted-foreground">
            1–{pageCount} · {t("review.v1.readable", { n: readable(row) })}
          </span>
        </label>
        {stylePicker("file-style-" + id, row.title, file)}
      </div>
      {changed && (
        <p
          role="alert"
          className="text-amber-700 dark:text-amber-200"
          data-testid={"review-changed-" + id}
        >
          {t("review.v1.changed")} · {previous.map((r) => r.startPage + "–" + r.endPage).join(", ")}
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="ml-2"
            data-testid={"review-keep-" + id}
            disabled={previous.some((r) => r.endPage > pageCount)}
            onClick={() => keep(row)}
          >
            {t("review.v1.reviewRange")}
          </Button>
        </p>
      )}
      {(["hidden", "unreadable", "partial", "readCheck", "vectorRead"] as const).map((state) => {
        const pages = row.pages.filter((p) => (p.state === "partial" ? partialLabel(p) : p.state) === state)
          .map((p) => p.page);
        return (
          pages.length > 0 && (
            <p
              key={state}
              data-testid={"review-" + state + "-" + id}
              className="text-muted-foreground"
            >
              {t("review.v1." + state)} · {pageRanges(pages)}
            </p>
          )
        );
      })}
      {outlineChapters(row).map((ch) => {
        const chapter = { ...file, startPage: ch.startPage, endPage: ch.endPage };
        return (
          <div key={ch.id} className="flex flex-wrap items-center gap-2 pl-4">
            <label className="flex min-w-0 flex-1 items-center gap-2">
              <input
                type="checkbox"
                data-testid={"review-chapter-" + id + "-" + ch.id}
                checked={covered(parts, chapter)}
                onChange={(e) => change(chapter, e.target.checked)}
              />
              <span className="min-w-0 [overflow-wrap:anywhere]"><DocExcerpt text={ch.title} /> · {ch.startPage}–{ch.endPage}</span>
            </label>
            {stylePicker("chapter-style-" + id + "-" + ch.id, ch.title, chapter)}
          </div>
        );
      })}
      <div className="flex flex-wrap items-center gap-2">
        <Input
          className="h-8 w-20"
          type="number"
          min={1}
          max={pageCount}
          value={from}
          data-testid={"review-from-" + id}
          aria-label={t("review.v1.from")}
          aria-invalid={invalid}
          onChange={(e) => {
            setFrom(e.target.value);
            setPendingStyle(undefined);
            validate(row, invalidBounds(e.target.valueAsNumber, Number(to)));
          }}
        />
        <span>–</span>
        <Input
          className="h-8 w-20"
          type="number"
          min={1}
          max={pageCount}
          value={to}
          data-testid={"review-to-" + id}
          aria-label={t("review.v1.to")}
          aria-invalid={invalid}
          onChange={(e) => {
            setTo(e.target.value);
            setPendingStyle(undefined);
            validate(row, invalidBounds(Number(from), e.target.valueAsNumber));
          }}
        />
        {stylePicker("range-style-" + id, row.title + " · " + from + "–" + to, range)}
        <Button
          variant="outline"
          size="sm"
          type="button"
          disabled={invalid}
          data-testid={"review-add-" + id}
          onClick={() => change(range, true, rangeStyle === "mixed" ? defaultStyle : rangeStyle)}
        >
          {t("review.v1.add")}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          type="button"
          disabled={invalid}
          data-testid={"review-remove-" + id}
          onClick={() => change(range, false)}
        >
          {t("review.v1.remove")}
        </Button>
      </div>
      {!!parts.length && (
        <p className="text-primary">
          {parts
            .map(
              ({ range: r, style }) =>
                r.startPage + "–" + r.endPage + " · " + t("review.v1." + style),
            )
            .join(", ")}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Input
          className="h-8 min-w-28 flex-1"
          aria-label={t("review.v1.chapterTitle")}
          placeholder={t("review.v1.chapterTitle")}
          data-testid={"review-chapter-title-" + id}
          value={title}
          onChange={(e) => setTitle(e.target.value)}
        />
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={invalid || !title.trim() || !row.revision}
          data-testid={"review-save-chapter-" + id}
          onClick={() => save({ ...range, title: title.trim() })}
        >
          {t("review.v1.saveChapter")}
        </Button>
      </div>
    </div>
  );
}
