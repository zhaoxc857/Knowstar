import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import type { PersonalSelection, ReviewDraft, ReviewPart, SourceSummary } from "@/lib/reviewIpc";
import { covered } from "./selection";

type RecordType = PersonalSelection["recordType"];
const recordTypes: RecordType[] = ["mistakes", "notes", "mastery", "attempts"];

export type PersonalBase = Pick<ReviewDraft, "parts" | "detail" | "outLang"> & {
  artifactId: string;
};

export function usePersonalOptions(rows: SourceSummary[], parts: ReviewPart[]) {
  const [checked, setChecked] = useState<string[]>([]);
  const [prepareRetests, setRetests] = useState(false);
  const chapters = rows.flatMap(({ materialId, revision, title, chapters, pages }) =>
    chapters.flatMap(({ id, title: name, startPage, endPage }) => {
      const range = { materialId, revision, startPage, endPage };
      if (
        !covered(parts, range) ||
        pages.slice(startPage - 1, endPage).some((p) => p.state === "hidden")
      )
        return [];
      return [{ id, label: title + " · " + name + " · " + startPage + "–" + endPage, range }];
    }),
  );
  const groups = recordTypes.map((recordType) => ({
    recordType,
    choices: chapters.map((chapter) => {
      const key = JSON.stringify([recordType, chapter.id, chapter.range]);
      return { ...chapter, key, selected: checked.includes(key) };
    }),
  }));
  // Filter synchronously before quoting. Forget removed grants so restoring
  // an earlier page selection never re-authorizes personal history.
  useEffect(() => {
    const active = groups.flatMap(({ choices }) =>
      choices.filter((choice) => choice.selected).map((choice) => choice.key),
    );
    if (active.length !== checked.length) setChecked(active);
  }, [groups, checked]);
  const selections: PersonalSelection[] = groups.flatMap(({ recordType, choices }) => {
    const ranges = choices.filter((choice) => choice.selected).map((choice) => choice.range);
    return ranges.length ? [{ recordType, ranges }] : [];
  });
  function toggle(key: string, include: boolean) {
    setChecked(include ? [...checked, key] : checked.filter((item) => item !== key));
  }
  function reset() {
    setChecked([]);
    setRetests(false);
  }
  return { groups, selections, toggle, reset, prepareRetests, setRetests };
}

export function PersonalOptions({
  state,
  append,
}: {
  state: ReturnType<typeof usePersonalOptions>;
  append?: boolean;
}) {
  const { t } = useTranslation();
  const { groups, selections, toggle, prepareRetests, setRetests } = state;
  return (
    <div className="space-y-2 text-xs">
      <details open={append} className="group/personal rounded-xl border bg-muted/15">
        <summary
          className="flex cursor-pointer list-none items-center gap-2 px-3 py-2.5 text-sm font-medium"
          data-testid="review-personal-options"
        >
          {t("review.v1.personalOptions")}
          <ChevronDown className="ml-auto size-4 group-open/personal:rotate-180" />
        </summary>
        <div className="space-y-2 px-3 pb-3">
          <p>{t("review.v1.personalHint")}</p>
          <p>{t("review.v1.masteryHint")}</p>
          {!groups[0].choices.length ? (
            <p>{t("review.v1.noChapters")}</p>
          ) : (
            <div className="grid gap-3 @min-[640px]/review-form:grid-cols-2">
              {groups.map(({ recordType, choices }) => (
                <fieldset key={recordType} className="min-w-0 max-h-40 space-y-1.5 overflow-auto">
                  <legend className="font-medium">{t("review.v1.personal_" + recordType)}</legend>
                  {choices.map(({ id, range, label, key, selected }) => (
                    <label key={key} className="flex items-center gap-2 [overflow-wrap:anywhere]">
                      <input
                        type="checkbox"
                        data-testid={
                          "review-personal-" + recordType + "-" + range.materialId + "-" + id
                        }
                        checked={selected}
                        onChange={(event) => toggle(key, event.target.checked)}
                      />
                      {label}
                    </label>
                  ))}
                </fieldset>
              ))}
            </div>
          )}
        </div>
      </details>
      {selections.length > 0 && (
        <div data-testid="review-personal-grants" className="space-y-1 [overflow-wrap:anywhere]">
          {groups.map(({ recordType, choices }) => {
            const selected = choices.filter((choice) => choice.selected);
            return (
              selected.length > 0 && (
                <p key={recordType}>
                  <strong>{t("review.v1.personal_" + recordType)}</strong>
                  {" · "}
                  {selected.map((choice) => choice.label).join(" / ")}
                </p>
              )
            );
          })}
        </div>
      )}
      {!append && (
        <>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              data-testid="review-prepare-retests"
              checked={prepareRetests}
              onChange={(event) => setRetests(event.target.checked)}
            />
            {t("review.v1.prepareRetests")}
          </label>
          <p className="text-muted-foreground">{t("review.v1.retestHint")}</p>
        </>
      )}
    </div>
  );
}
