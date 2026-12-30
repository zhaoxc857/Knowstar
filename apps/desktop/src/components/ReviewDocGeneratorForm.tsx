import { useStore } from "zustand";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { ReviewModelSelect } from "./review/ReviewModelSelect";
import {
  ReviewPreparation,
  ReviewRanges,
  useReviewRanges,
  useReviewSources,
} from "./review/ReviewRanges";
import { PersonalOptions, usePersonalOptions, type PersonalBase } from "./review/PersonalOptions";
import { outlineChapters, pageRanges, partialLabel, styles } from "./review/selection";
import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertCircle, Check, ChevronDown, Coins, Loader2, Wand2 } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { MAX_ADDON_SKILLS, formatSkillStars } from "@/components/SkillAddonSelector";
import { ReviewCustomization, ReviewDetail, ReviewFooter, ReviewGoal, ReviewLanguage } from "./review/ReviewFormFields";
import { ChapterReviewEditor } from "./review/ChapterReviewEditor";
import { localizedSkillText, useSkillCatalog } from "@/features/skills/useSkillCatalog";
import { formatCny } from "@/lib/cost";
import { usePlanTarget, useReviewQuote } from "./review/useReviewQuote";
import { useSourceBusy } from "./review/PrepareSelection";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Label, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, isAppError, type Material, type ModelRef, type TaskView } from "@/lib/ipc";
import type {
  QuoteLine,
  ReviewDraft,
  ReviewQuote,
  ReviewStyle,
  SourceSummary,
} from "@/lib/reviewIpc";
import { cn } from "@/lib/utils";

export interface ReviewDocGeneratorFormProps {
  active?: boolean;
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  materials: Material[];
  initialGoalHint?: string;
  initialStyle?: ReviewStyle;
  base?: PersonalBase;
  layout?: "modal" | "inline";
  onTaskStarted?: (task: TaskView) => void;
  onNavigateAway?: () => void;
  onCancel?: () => void;
  onStartingChange?: (starting: boolean) => void;
}

const DETAIL_TIERS = ["brief", "standard", "deep"] as const;

function quoteRows({ lines, targets }: ReviewQuote) {
  // Targets follow the token-bearing lines within each kind. Fully reused
  // analysis has a row but no model call, so it consumes no target.
  const byKind = new Map<QuoteLine["kind"], ReviewQuote["targets"]>();
  for (const target of targets) {
    const group = byKind.get(target.kind);
    if (group) group.push(target);
    else byKind.set(target.kind, [target]);
  }
  return lines.map((line) => ({
    line,
    target: line.promptTokens || line.completionTokens ? byKind.get(line.kind)?.shift() : undefined,
  }));
}

export function ReviewDocGeneratorForm(props: ReviewDocGeneratorFormProps) {
  const qc = useQueryClient();
  const { generation, restoring } = useStore(materialImportQueue(qc).workspace);
  if (props.active === false || restoring) return null;
  // Changing scope or restoring a workspace must never carry consent to read
  // study history into the next editor.
  const key = JSON.stringify([generation, props.scopeKind, props.scopeId, props.base?.artifactId]);
  return <ReviewMode key={key} {...props} generation={generation} />;
}

function ReviewMode({ generation, ...props }: ReviewDocGeneratorFormProps & { generation: number }) {
  const { scopeKind, scopeId, materials } = props;
  const [chapters, setChapters] = useState(false);
  const { t } = useTranslation();
  const groups = [...new Set(materials.map((m) => m.courseId ?? ""))];
  const [locked, setLocked] = useState(false);
  const [selected, setSelected] = useState("");
  const plan = scopeKind === "plan";
  const courses = useQuery({
    queryKey: ["courses"],
    queryFn: async () => (await api.courseList()) ?? [],
    enabled: !chapters && plan && groups.length > 1,
  });
  const group = plan ? (groups.includes(selected) ? selected : groups[0]) : undefined;
  const session = JSON.stringify([generation, scopeKind, scopeId, group, props.base?.artifactId]);
  const scoped = materials.filter((m) =>
    scopeKind === "course"
      ? m.courseId === scopeId
      : plan
        ? (m.courseId ?? "") === group
        : m.id === scopeId,
  );
  return (
    <>
      {!props.base && (
        <div className={cn("space-y-1.5", props.layout === "modal" ? "px-5 pt-3" : "mb-3")}>
          <div role="group" aria-label={t("review.v1.writingMode")}
            className="inline-flex max-w-full items-center rounded-lg border bg-muted/40 p-1">
            {[false, true].map((useChapters) => (
              <button
                key={String(useChapters)}
                type="button"
                data-testid={useChapters ? "review-mode-chapters" : "review-mode-pages"}
                disabled={locked}
                aria-pressed={chapters === useChapters}
                className={cn(
                  "rounded-md px-3 py-1.5 text-xs font-medium disabled:opacity-60",
                  chapters === useChapters
                    ? "ks-glass-pill bg-background text-foreground"
                    : "text-muted-foreground hover:text-foreground",
                )}
                onClick={() => setChapters(useChapters)}
              >
                {t(useChapters ? "review.v1.chapterMode" : "review.v1.pageMode")}
              </button>
            ))}
          </div>
          <p className="text-xs text-muted-foreground">{t("review.v1.chapterModeHint")}</p>
        </div>
      )}
      {!chapters && plan && groups.length > 1 && (
        <div className={props.layout === "modal" ? "px-5 pt-3" : ""}>
          <Label htmlFor="review-plan-course">{t("reviewStudio.selectCourseLabel")}</Label>
          <Select
            id="review-plan-course"
            data-testid="review-plan-course"
            value={group}
            disabled={locked}
            onChange={(e) => setSelected(e.target.value)}
          >
            {groups.map((id) => (
              <option key={id} value={id}>
                {courses.data?.find((c) => c.id === id)?.title ??
                  materials.find((m) => (m.courseId ?? "") === id)?.title}
              </option>
            ))}
          </Select>
        </div>
      )}
      {chapters ? (
        <ChapterReviewEditor
          {...props}
          generation={generation}
          materials={plan ? materials : scoped}
          initialGoalHint={props.initialGoalHint || (props.initialStyle === "cram" ? t("review.studyGuide.presets.cramHint") : "")}
          onLocked={setLocked}
        />
      ) : (
        <ReviewEditor
          key={session}
          {...props}
          materials={scoped}
          generation={generation}
          onLocked={setLocked}
          session={session}
        />
      )}
    </>
  );
}

function ReviewEditor({
  session,
  generation,
  onLocked,
  scopeKind,
  scopeId,
  materials,
  initialGoalHint = "",
  initialStyle,
  base,
  layout = "inline",
  onTaskStarted,
  onNavigateAway,
  onCancel,
  onStartingChange,
}: ReviewDocGeneratorFormProps & {
  generation: number;
  session: string;
  onLocked: (locked: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();

  const [modelOverride, setModelOverride] = useState<ModelRef | null>(null);
  const [goalHint, setGoalHint] = useState(initialGoalHint);
  const [forceReanalysis, setForceReanalysis] = useState(false);
  const [selectedAddonIds, setSelectedAddonIds] = useState<string[]>([]);
  const [detailTier, setDetailTier] = useState<ReviewDraft["detail"]>("standard");
  const [outLang, setOutLang] = useState("@ui");
  const [customTitle, setCustomTitle] = useState("");
  const [customPrompt, setCustomPrompt] = useState("");

  const [enableError, setEnableError] = useState<string | null>(null);
  const [enabling, setEnabling] = useState<string | null>(null);

  const ranges = useReviewRanges(materials, session, generation, initialStyle);
  const writing = useSourceBusy();
  const appendSources = useReviewSources(generation, [
    ...new Set(base?.parts.map(({ range }) => range.materialId)),
  ]);
  const sources = base ? appendSources : ranges.sources;
  const parts = base ? base.parts : ranges.parts;
  const rows = base ? (appendSources.data ?? []) : ranges.rows;
  const { readyMaterials } = ranges;
  const options = usePersonalOptions(rows, parts);
  const personal = options.selections.length
    ? { baseArtifactId: base?.artifactId ?? null, selections: options.selections }
    : null;
  const currentSources =
    base &&
    sources.isSuccess &&
    !sources.isFetching &&
    parts.every(({ range }) =>
      rows.some(
        (row) =>
          row.materialId === range.materialId &&
          row.revision === range.revision &&
          range.endPage <= row.pageCount,
      ),
    );
  const skillsQuery = useSkillCatalog(!base);
  const addonCandidates = (skillsQuery.data ?? []).filter(
    (s) =>
      s.source !== "builtin" &&
      (s.stage === "any" || s.stage === "review") &&
      s.scope.includes(scopeKind) &&
      !["ks.review.study-guide", "ks.review.cram-sheet"].includes(s.id),
  );
  const addonSkillIds = selectedAddonIds.filter((id) =>
    addonCandidates.some((s) => s.id === id && s.enabled),
  );
  const enable = async (id: string) => {
    if (enabling || starting) return;
    setEnabling(id);
    setEnableError(null);
    try {
      await api.skillToggle(id, true);
      await qc.invalidateQueries({ queryKey: ["skills"] }, { throwOnError: true });
    } catch (err) {
      setEnableError(errorText(err));
    } finally {
      setEnabling(null);
    }
  };
  const effectiveLang = outLang === "@ui" ? i18n.language : outLang;
  const draft: ReviewDraft | null = base
    ? currentSources && personal && !writing
      ? {
          ...(modelOverride && { modelOverride }),
          scopeKind: "course",
          scopeId,
          parts: base.parts,
          detail: base.detail,
          outLang: base.outLang,
          addonSkillIds: [],
          title: null,
          customPrompt: null,
          forceReanalysis: false,
          prepareRetests: false,
          personal,
        }
      : null
    : ranges.valid && !enabling && !writing
      ? {
          ...(modelOverride && { modelOverride }),
          ...(!forceReanalysis && { directSource: true }),
          scopeKind,
          scopeId,
          parts,
          addonSkillIds,
          detail: detailTier,
          title: customTitle.trim() || null,
          customPrompt: [goalHint.trim(), customPrompt.trim()].filter(Boolean).join("\n") || null,
          outLang: effectiveLang.toLowerCase().startsWith("zh") ? "zh-CN" : "en-US",
          personal,
          forceReanalysis,
          prepareRetests: options.prepareRetests,
        }
      : null;
  const costQuery = useReviewQuote(draft, session, (task) => {
    ranges.clear();
    options.reset();
    onTaskStarted?.(task);
  });
  const { starting, uncertain } = costQuery;
  // An empty personal-only quote has no model target. An explicitly free
  // target, in contrast, can still process the selected records.
  const { correcting } = ranges;
  const canStart = Boolean(
    !correcting && costQuery.canStart &&
      (!base || costQuery.data?.targets.some((target) => target.kind.startsWith("personal_"))),
  );
  const startError = enableError || (costQuery.startError ? errorText(costQuery.startError) : null);
  useEffect(() => {
    onStartingChange?.(starting || writing || correcting);
    onLocked(starting || uncertain || writing || correcting);
  }, [onStartingChange, onLocked, starting, uncertain, writing, correcting]);
  const displayMaterialCount = sources.data
    ? new Set(parts.map((p) => p.range.materialId)).size
    : readyMaterials.length;
  const displayPages = sources.data
    ? parts.reduce((sum, p) => sum + p.range.endPage - p.range.startPage + 1, 0)
    : readyMaterials.reduce((sum, m) => sum + m.pageCount, 0);
  // An unprocessed slide deck has a local navigation entry for every page.
  // A partial chapter count on a mixed selection also misstates its coverage.
  const displaySections = rows.reduce<number | null>((sum, row) => {
    const selected = parts.filter(({ range }) => range.materialId === row.materialId);
    if (sum == null || selected.length === 0) return sum;
    const chapters = outlineChapters(row);
    if (!chapters.length) return null;
    return sum + chapters.filter((ch) =>
      selected.some(({ range }) => ch.endPage >= range.startPage && ch.startPage <= range.endPage),
    ).length;
  }, 0);
  const estimateErrorIsRoleUnconfigured =
    isAppError(costQuery.error) && costQuery.error.code === "role_not_configured";

  const modelSelect = (
    <ReviewModelSelect
      value={modelOverride}
      onChange={setModelOverride}
      defaultModel={[...new Set(costQuery.data?.targets.map((target) => target.modelId))].join(
        " / ",
      )}
    />
  );

  function composeFields() {
    return (
      <>
        <ReviewRanges
          state={ranges}
          disabled={starting || uncertain || writing}
          onNavigateAway={onNavigateAway}
        />

        {/* Primary Review Skill Selection */}
        <div className="space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <Label className="flex items-center gap-1.5">
              <Wand2 className="size-3.5 text-primary" />
              {t("review.v1.style")}
            </Label>
          </div>

          <div className="grid grid-cols-2 gap-1.5 @min-[520px]/review-form:grid-cols-4">
            {styles.map((style) => (
              <button
                key={style}
                type="button"
                data-testid={
                  style === "layered"
                    ? "review-primary-skill-ks.review.study-guide"
                    : "review-style-" + style
                }
                aria-pressed={ranges.defaultStyle === style}
                onClick={() => ranges.setStyle(style)}
                className={cn(
                  "rounded-lg border px-2 py-2 text-center",
                  ranges.defaultStyle === style
                    ? "ks-glass-pill border-primary bg-primary/10 ring-1 ring-primary/30"
                    : "ks-glass-surface hover:border-primary/50",
                )}
              >
                <span className="text-xs font-medium text-foreground">
                  {t("review.v1." + style)}
                </span>
              </button>
            ))}
          </div>
          <p className="text-xs text-muted-foreground">
            {t("review.v1.hint_" + ranges.defaultStyle)}
          </p>
        </div>
        <div className="grid items-start gap-3 @min-[440px]/review-form:grid-cols-2">
          {modelSelect}
          <ReviewDetail detailTier={detailTier} detailValues={DETAIL_TIERS} onChange={setDetailTier} />
        </div>
        <details data-testid="review-more" className="group/more text-sm">
          <summary
            data-testid="review-more-toggle"
            className="flex cursor-pointer list-none items-center gap-1 py-1 font-medium text-muted-foreground hover:text-foreground"
          >
            {t("review.v1.more")}
            <ChevronDown className="size-4 group-open/more:rotate-180" />
          </summary>
          <div className="space-y-4 pt-3">
            <ReviewGoal goalHint={goalHint} onChange={setGoalHint} />
            <ReviewLanguage outLang={outLang} onChange={setOutLang} />
            <ReviewCustomization
              customTitle={customTitle}
              customPrompt={customPrompt}
              setCustomTitle={setCustomTitle}
              setCustomPrompt={setCustomPrompt}
            />

            <div className="space-y-2.5">
              <div className="flex items-center justify-between">
                <Label>{t("review.v1.addons")}</Label>
                <div className="flex items-center gap-2">
                  <Link
                    to="/skills"
                    onClick={starting || uncertain ? (e) => e.preventDefault() : onNavigateAway}
                    className="text-xs text-primary hover:underline"
                  >
                    {t("skills.manageLink")}
                  </Link>
                </div>
              </div>
              <p className="text-[11px] text-muted-foreground">
                {t("review.studyGuide.addonsDesc", { max: MAX_ADDON_SKILLS })}
              </p>
              {skillsQuery.error && <p role="alert">{errorText(skillsQuery.error)}</p>}
              <div className="grid max-h-48 gap-2 overflow-y-auto @min-[640px]/review-form:grid-cols-2">
                {addonCandidates.map((skill) => {
                  const selected = addonSkillIds.includes(skill.id);
                  const locked = !selected && addonSkillIds.length >= MAX_ADDON_SKILLS;
                  const stars = skill.attribution?.stars;
                  return (
                    <div
                      key={skill.id}
                      className={cn(
                        "flex min-w-0 items-center gap-2 rounded-xl border p-2.5",
                        selected
                          ? "ks-glass-pill border-primary bg-primary/10"
                          : "ks-glass-surface",
                      )}
                    >
                      <button
                        type="button"
                        aria-pressed={selected}
                        data-testid={`review-addon-rec-${skill.id}`}
                        className="min-w-0 flex-1 text-left text-xs disabled:opacity-60"
                        disabled={!skill.enabled || locked || starting}
                        onClick={() =>
                          setSelectedAddonIds(
                            selected
                              ? addonSkillIds.filter((id) => id !== skill.id)
                              : [...addonSkillIds, skill.id],
                          )
                        }
                      >
                        <span className="flex items-center gap-1 font-medium">
                          {selected && <Check className="size-3.5 shrink-0 text-primary" />}
                          <span className="truncate">
                            {localizedSkillText(skill.name, i18n.language, skill.id)}
                          </span>
                          {stars !== undefined && <Badge>★ {formatSkillStars(stars)}</Badge>}
                        </span>
                        <span className="line-clamp-2 text-[11px] text-muted-foreground">
                          {localizedSkillText(skill.description, i18n.language, "")}
                        </span>
                      </button>
                      {!skill.enabled && (
                        <Button
                          variant="outline"
                          type="button"
                          size="sm"
                          data-testid={`review-enable-${skill.id}`}
                          disabled={Boolean(enabling) || starting || locked}
                          onClick={() => void enable(skill.id)}
                        >
                          {t("review.v1.enable")}
                        </Button>
                      )}
                    </div>
                  );
                })}
              </div>
              {addonSkillIds.length >= MAX_ADDON_SKILLS && (
                <p role="status" className="text-xs">
                  {t("skills.addons.maxReached", { max: MAX_ADDON_SKILLS })}
                </p>
              )}
            </div>

            <PersonalOptions state={options} />
            {!rows.some((row) => row.pdfPreview) && (
              <ReviewPreparation state={ranges} disabled={starting || uncertain || writing} />
            )}
            <label className="flex items-center gap-2 text-xs">
              <input
                type="checkbox"
                data-testid="review-force"
                checked={forceReanalysis}
                onChange={(e) => setForceReanalysis(e.target.checked)}
              />
              {t("review.v1.force")}
            </label>
          </div>
        </details>
        {(personal || options.prepareRetests || forceReanalysis) && (
          <div className="space-y-1 text-xs text-amber-700 dark:text-amber-200">
            {personal && (
              <p>
                {t("review.v1.personalSeparate")} ·{" "}
                {personal.selections
                  .map((choice) => t("review.v1.personal_" + choice.recordType))
                  .join(" / ")}
              </p>
            )}
            {options.prepareRetests && <p>{t("review.v1.prepareRetests")}</p>}
            {forceReanalysis && <p>{t("review.v1.force")}</p>}
          </div>
        )}
      </>
    );
  }

  const body = (
    <div
      className={cn(
        "@container/review-form min-w-0 space-y-3",
        layout === "modal" && "min-h-0 flex-1 overflow-y-auto px-5 py-4",
      )}
    >
      {base ? (
        <div className="space-y-1 text-xs" data-testid="review-append-ranges">
          {parts.map(({ range, style }, i) => (
            <p key={i}>
              {rows.find((row) => row.materialId === range.materialId)?.title ?? range.materialId}
              {" · "}
              {range.startPage}–{range.endPage} · {t("review.v1." + style)}
            </p>
          ))}
          {sources.isSuccess && !sources.isFetching && !currentSources && (
            <p role="alert">{t("review.v1.appendUnavailable")}</p>
          )}
        </div>
      ) : readyMaterials.length === 0 ? (
        <div
          data-testid="review-doc-no-ready-materials"
          className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
        >
          <AlertCircle className="size-4 shrink-0" />
          <span>{t("review.studyGuide.noReadyMaterials")}</span>
        </div>
      ) : (
        <div
          data-testid="review-doc-scope-summary"
          className="flex flex-wrap items-center gap-2 text-sm"
        >
          <span className="font-medium text-foreground">
            {t(displaySections ? "review.studyGuide.scopeSummary" : "review.studyGuide.scopeMaterials", {
              materials: displayMaterialCount,
              pages: displayPages,
              sections: displaySections ?? undefined,
            })}
          </span>
        </div>
      )}

      <fieldset
        className="min-w-0 space-y-3"
        disabled={starting || uncertain || writing}
        onChangeCapture={(event) => {
          if (event.target instanceof Element && !event.target.closest("[data-review-prepare]"))
            costQuery.invalidate();
        }}
        onClickCapture={(event) => {
          if (
            event.target instanceof Element &&
            event.target.closest("button") &&
            !event.target.closest("[data-review-prepare]")
          )
            costQuery.invalidate();
        }}
      >
        {!base && composeFields()}
        {sources.error && (
          <div role="alert" className="flex flex-wrap items-center gap-2 text-xs text-destructive">
            {errorText(sources.error)}
            <Button variant="outline" size="sm" type="button" disabled={sources.isFetching}
              onClick={() => void sources.refetch()}>
              {t("common.retry")}
            </Button>
          </div>
        )}
        {base && currentSources && (
          <>
            {modelSelect}
            <PersonalOptions state={options} append />
          </>
        )}
      </fieldset>
      {/* Cost estimate */}
      {draft && !uncertain && (
        <div
          data-testid="review-doc-cost-estimate"
          className="ks-glass-surface min-h-[66px] rounded-xl border px-3 py-2.5 text-xs transition-opacity duration-150"
        >
          {costQuery.isLoading ? (
            <div className="mt-1 flex items-center gap-2 text-muted-foreground">
              <Loader2 className="size-3.5 animate-spin" />
              <span>{t("generate.estimatingCost")}</span>
            </div>
          ) : estimateErrorIsRoleUnconfigured ? (
            <div className="mt-1 flex flex-wrap items-center justify-between gap-2 text-amber-800 dark:text-amber-300">
              <span>{errorText(costQuery.error)}</span>
              <Link
                to="/settings?tab=models"
                onClick={starting || uncertain ? (e) => e.preventDefault() : onNavigateAway}
                className="font-medium text-primary hover:underline"
              >
                {t("playground.goSettings")}
              </Link>
            </div>
          ) : costQuery.error ? (
            <div className="mt-1 text-destructive">
              {errorText(costQuery.error)}
              <Button variant="outline" size="sm" type="button" onClick={costQuery.invalidate}>
                {t("review.v1.retry")}
              </Button>
            </div>
          ) : costQuery.data ? (
            <>
              <ReviewPrice quote={costQuery.data} rows={rows} draft={draft} />
              {draft.directSource && (
                <p className="mt-1 text-muted-foreground">{t("review.v1.directHint")}</p>
              )}
            </>
          ) : null}
        </div>
      )}

      {uncertain && (
        <div className="flex flex-wrap items-center gap-2 text-sm" role="alert">
          {t("review.v1.uncertain")}
          <Button
            size="sm"
            type="button"
            disabled={starting}
            data-testid="review-replay"
            onClick={() => void costQuery.start(true)}
          >
            {t("review.v1.replay")}
          </Button>
        </div>
      )}
      {startError && !uncertain && (
        <div
          role="alert"
          data-testid="review-doc-start-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {startError}
        </div>
      )}
    </div>
  );

  const footer = (
    <ReviewFooter
      layout={layout}
      onCancel={onCancel}
      canStart={canStart}
      busy={starting || writing || correcting}
      starting={starting}
      onSubmit={() => void costQuery.start()}
      append={Boolean(base)}
    />
  );

  if (layout === "modal") {
    return (
      <>
        {body}
        {footer}
      </>
    );
  }

  return (
    <div className="space-y-5">
      {body}
      {footer}
    </div>
  );
}

function summarizeWarnings(quote: ReviewQuote, rows: SourceSummary[]) {
  const sources = new Map(rows.map((row) => [row.materialId, row]));
  const counts = { partial: 0, unreadable: 0, vectorRead: 0, readCheck: 0 };
  const byFile = new Map<string, Record<keyof typeof counts, number[]>>();
  const other = new Set<string>();
  for (const warning of quote.warnings) {
    if (warning === "price_unknown") continue;
    const match =
      /^(.*) 第 (\d+) 页(仅部分可读|无可读正文)$/.exec(warning) ??
      /^(.*) p\.(\d+): (partial|unreadable)$/.exec(warning);
    if (!match) {
      other.add(warning);
      continue;
    }
    const [, materialId, page, state] = match;
    const group = byFile.get(materialId) ?? { partial: [], unreadable: [], vectorRead: [], readCheck: [] };
    const kind = state === "partial" || state === "仅部分可读"
      ? partialLabel(sources.get(materialId)?.pages[Number(page) - 1])
      : "unreadable";
    group[kind].push(Number(page));
    counts[kind]++;
    byFile.set(materialId, group);
  }
  return {
    ...counts,
    other: [...other],
    files: [...byFile].map(([id, pages]) => ({ id, title: sources.get(id)?.title, ...pages })),
  };
}

function ReviewPrice({
  quote,
  rows,
  draft,
}: {
  quote: ReviewQuote;
  rows: SourceSummary[];
  draft: ReviewDraft;
}) {
  const { t } = useTranslation();
  const summary = summarizeWarnings(quote, rows);
  const onPlan = usePlanTarget();
  const unknown =
    quote.lines.some((line) => line.costCny === null) || quote.warnings.includes("price_unknown");
  const amount = quote.lines.reduce((sum, line) => sum + (line.costCny ?? 0), 0);
  const planOnly = unknown && !amount && quote.targets.length > 0 && quote.targets.every(onPlan);
  const cost = unknown ? "¥" + amount.toFixed(4) : formatCny(amount);
  return (
    <details data-testid="review-price-details" className="group/price">
      <summary
        data-testid="review-price-toggle"
        className="flex cursor-pointer list-none flex-wrap items-center gap-x-2 gap-y-1"
      >
        <Coins className="size-3.5 text-primary" />
        <span data-testid="review-known-subtotal" className="font-medium text-foreground">
          {planOnly ? t("review.v1.subscriptionUsage") :
            t(unknown ? "review.v1.subtotal" : "generate.estimateCostCny", { cost })}
        </span>
        {unknown && !planOnly && (
          <span className="text-amber-700 dark:text-amber-200">{t("review.v1.unknownPrice")}</span>
        )}
        {summary.partial > 0 && (
          <span className="text-amber-700 dark:text-amber-200">
            {t("review.v1.partialCount", { n: summary.partial })}
          </span>
        )}
        {summary.readCheck > 0 && (
          <span className="text-amber-700 dark:text-amber-200">
            {t("review.v1.readCheckCount", { n: summary.readCheck })}
          </span>
        )}
        {summary.vectorRead > 0 && (
          <span>{t("review.v1.vectorCount", { n: summary.vectorRead })}</span>
        )}
        {summary.unreadable > 0 && (
          <span className="text-amber-700 dark:text-amber-200">
            {t("review.v1.missingCount", { n: summary.unreadable })}
          </span>
        )}
        <span className="ml-auto flex items-center gap-1 text-muted-foreground">
          {t("review.v1.breakdown")}
          <ChevronDown className="size-3.5 group-open/price:rotate-180" />
        </span>
      </summary>
      <div className="mt-3 max-h-52 space-y-2 overflow-auto text-muted-foreground">
        <p>{t("review.v1.local")}</p>
        {draft.prepareRetests && quote.maxRetestCount === 0 && (
          <p data-testid="review-retest-max">
            {t("review.v1.retestMax", { n: quote.maxRetestCount })}
          </p>
        )}
        {quoteRows(quote).map(({ line, target }, i) => (
          <div key={i} className="flex flex-wrap gap-2">
            {t("review.v1." + line.kind)}
            {line.kind === "retest" && (
              <span>{t("review.v1.retestMax", { n: quote.maxRetestCount })}</span>
            )}
            {target && <span className="min-w-0 [overflow-wrap:anywhere]">{target.modelId}</span>}
            <Badge>
              {t("generate.estimateTokens", {
                prompt: line.promptTokens,
                completion: line.completionTokens,
              })}
            </Badge>
            <Badge data-testid={line.costCny === null ? "review-unknown-" + line.kind : undefined}>
              {line.costCny === null
                ? t(target && onPlan(target) ? "review.v1.subscription" : "review.v1.unknown")
                : t("generate.estimateCostCny", { cost: "¥" + line.costCny.toFixed(4) })}
            </Badge>
            {line.kind === "analysis" && (
              <span data-testid="review-analysis-reused">
                {t("review.v1.reused", { n: line.reusedUnits })}
              </span>
            )}
          </div>
        ))}
        {summary.files.map((file) => (
          <div key={file.id} className="break-words text-amber-700 dark:text-amber-200">
            {file.title && <strong>{file.title} · </strong>}
            {(["unreadable", "partial", "readCheck", "vectorRead"] as const).map((kind) =>
              file[kind].length > 0 && (
                <span key={kind} className={kind === "vectorRead" ? "text-muted-foreground" : undefined}>
                  {t("review.v1." + kind)} · {pageRanges(file[kind])}{" "}
                </span>
              )
            )}
          </div>
        ))}
        {summary.other.map((warning) => (
          <p key={warning}>{warning}</p>
        ))}
      </div>
    </details>
  );
}
