import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import i18n from "@/i18n";
import { api, type Material } from "@/lib/ipc";
import { decodeReviewQuote, decodeSourceList } from "@/lib/reviewIpc";
import source from "@/lib/review-fixtures/source.json";
import personal from "@/lib/review-fixtures/personal.json";
import quote from "@/lib/review-fixtures/quote.json";
import { renderWithProviders } from "@/test/testUtils";

const get = (id: string) => screen.getByTestId("review-" + id);
const click = (id: string) => fireEvent.click(get(id));
const change = (id: string, value: string) => fireEvent.change(get(id), { target: { value } });

function setup() {
  const rows = decodeSourceList(source);
  const materials = rows.map(
    (row) =>
      ({
        id: row.materialId,
        courseId: "digital",
        title: row.title,
        parseStatus: "ready",
        pageCount: row.pageCount,
      }) as Material,
  );
  vi.spyOn(api, "skillList").mockResolvedValue([]);
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
  const start = vi.spyOn(api, "reviewStart");
  renderWithProviders(
    <ReviewDocGeneratorModal
      isOpen
      onClose={() => {}}
      scopeKind="course"
      scopeId="digital"
      materials={materials}
    />,
  );
  click("more-toggle");
  const latest = async () => {
    await waitFor(() => expect(get("doc-start-btn")).toBeEnabled());
    return estimate.mock.calls.at(-1)![0];
  };
  return { latest, start, rows, estimate };
}

describe("Personal chapter permissions", () => {
  afterEach(() => vi.restoreAllMocks());

  it("authorizes only the requested type for each full chapter, with no implicit retests", async () => {
    const { latest, start, estimate } = setup();
    expect(await latest()).toMatchObject({ personal: null, prepareRetests: false });
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    click("file-beta");
    click("chapter-beta-beta-c");
    click("personal-options");
    expect(screen.getByText(i18n.t("review.v1.personalHint"))).toBeVisible();
    expect(screen.getByText(i18n.t("review.v1.masteryHint"))).toBeVisible();
    for (const kind of ["mistakes", "notes", "attempts", "mastery"]) {
      expect(get("personal-" + kind + "-alpha-alpha-c")).not.toBeChecked();
      expect(get("personal-" + kind + "-beta-beta-c")).not.toBeChecked();
    }
    click("personal-notes-beta-beta-c");
    click("personal-mistakes-alpha-alpha-c");
    expect(await latest()).toEqual({ ...personal.draft, directSource: true, prepareRetests: false });
    click("personal-options");
    const visible = get("personal-grants");
    expect(visible).toBeVisible();
    expect(visible).toHaveTextContent(i18n.t("review.v1.personal_mistakes"));
    expect(visible).toHaveTextContent(i18n.t("review.v1.personal_notes"));
    expect(visible).toHaveTextContent(/数电甲.*8.*10/);
    expect(visible).toHaveTextContent(/数电乙.*14/);
    expect(screen.queryByText(i18n.t("review.v1.general"))).toBeNull();
    estimate.mockResolvedValueOnce(decodeReviewQuote(personal.quote));
    click("prepare-retests");
    expect(get("doc-start-btn")).toBeDisabled();
    expect(await latest()).toEqual({ ...personal.draft, directSource: true });
    click("price-toggle");
    expect(get("unknown-retest").parentElement).toHaveTextContent(
      i18n.t("review.v1.retestMax", { n: 2 }),
    );
    expect(get("unknown-personal_mistakes")).toBeVisible();
    expect(get("unknown-personal_notes")).toBeVisible();
    expect(get("known-subtotal")).toHaveTextContent("0.2000");
    expect(start).not.toHaveBeenCalled();
  });

  it("revokes a deselected chapter permanently, without affecting another type or split styles", async () => {
    const { latest } = setup();
    await latest();
    click("scope-custom-btn");
    click("personal-options");
    click("personal-mastery-alpha-alpha-c");
    click("personal-attempts-beta-beta-c");
    change("from-alpha", "9");
    change("to-alpha", "9");
    change("range-style-alpha", "exam");
    const [alpha, beta] = personal.draft.parts;
    const attempts = { recordType: "attempts", ranges: [beta.range] };
    expect((await latest()).personal?.selections).toEqual([
      { recordType: "mastery", ranges: [alpha.range] },
      attempts,
    ]);
    click("chapter-alpha-alpha-c");
    change("from-alpha", "8");
    change("to-alpha", "9");
    click("add-alpha");
    expect(screen.queryByTestId("review-personal-mastery-alpha-alpha-c")).toBeNull();
    expect((await latest()).personal?.selections).toEqual([attempts]);
    click("chapter-alpha-alpha-c");
    expect(get("personal-mastery-alpha-alpha-c")).not.toBeChecked();
    expect((await latest()).personal?.selections).toEqual([attempts]);
    click("personal-attempts-beta-beta-c");
    expect((await latest()).personal).toBeNull();
  });

  it("excludes a chapter containing hidden pages and never grants a whole file in its place", async () => {
    const { latest, rows } = setup();
    rows[0].chapters = [];
    rows[1].chapters[0].startPage = 1;
    expect(await latest()).toMatchObject({ personal: null });
    click("personal-options");
    expect(screen.getByText(i18n.t("review.v1.noChapters"))).toBeVisible();
    expect(screen.queryByTestId("review-personal-notes-beta-beta-c")).toBeNull();
  });
});
