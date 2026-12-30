import { describe, expect, it } from "vitest";
import type { MistakeView, QuestionView, ReviewCardView } from "@/lib/ipc";
import { buildReviewSprint, readPace, recordPace } from "./sprintPlanner";

const now = 20 * 86_400_000;
const card = (id: string, extra: Partial<ReviewCardView> = {}) => ({
  id, dueAt: now, front: id, state: "review", reps: 1, lapses: 0, kpId: null, ...extra,
} as ReviewCardView);
const mistake = (id: string, extra: Partial<MistakeView> = {}) => ({
  id, stem: id, status: "open", courseId: "c", createdAt: now, updatedAt: now,
  variantQuestionIds: [], ...extra,
} as MistakeView);
const variant = (id: string, extra: Partial<QuestionView> = {}) => ({
  id, stem: id, courseId: "c", source: "variant", kind: "tf", options: [], ...extra,
} as QuestionView);

describe("review sprint", () => {
  it("packs whole tasks in 15 minutes from 500 due items and reports the actual remainder", () => {
    const cards = Array.from({ length: 480 }, (_, i) => card(String(i)));
    const mistakes = Array.from({ length: 20 }, (_, i) => mistake(String(i)));
    const plan = buildReviewSprint({ cards, mistakes, budgetSeconds: 900, now });
    expect(plan.seconds).toBe(900);
    expect(plan.tasks.reduce((total, task) => total + task.seconds, 0)).toBe(900);
    expect(plan.tasks.some((task) => task.kind === "card")).toBe(true);
    expect(plan.tasks.some((task) => task.kind === "mistake")).toBe(true);
    expect(new Set(plan.tasks.map((task) => task.id)).size).toBe(plan.tasks.length);
    expect(plan.deferred).toBe(500 - plan.tasks.length);
    expect(new Set([...plan.tasks, ...plan.deferredTasks].map(task => task.id)).size).toBe(500);
    expect(cards[0].dueAt).toBe(now);
    expect(mistakes[0].status).toBe("open");
  });

  it("uses the card's timing, then recent pace, and passes over tasks longer than the remaining time", () => {
    const cards = [
      card("long", { meanSeconds: 121, lapses: 2 }),
      card("short", { meanSeconds: 22.2 }),
      card("unseen", { meanSeconds: Number.NaN }),
    ];
    const plan = buildReviewSprint({
      cards, mistakes: [mistake("m")], pace: { card: 35 }, budgetSeconds: 60, now,
    });
    expect(plan.tasks.map(({ id, seconds }) => [id, seconds])).toEqual([
      ["card:short", 23], ["card:unseen", 35],
    ]);
    expect(plan.seconds).toBe(58);
    expect(plan.deferred).toBe(2);
    for (const budgetSeconds of [-1, 0, 10, NaN]) {
      expect(buildReviewSprint({ cards, mistakes: [], now, budgetSeconds }).tasks).toEqual([]);
    }
  });

  it("gives priority to memory lapses and actual mistakes for the same concept, ignoring future cards", () => {
    const cards = [
      card("new", { state: "new", dueAt: 0 }),
      card("future", { dueAt: now + 1, lapses: 5 }),
      card("other"), card("related", { kpId: "kp" }),
      card("repeat", { lapses: 2, dueAt: now - 3 * 86_400_000 }),
    ];
    const plan = buildReviewSprint({
      cards, mistakes: [mistake("m", { kpIds: ["kp"], kpId: "kp" })], budgetSeconds: 60, now,
    });
    expect(plan.tasks).toMatchObject([
      { id: "card:repeat", days: 3 }, { id: "card:related", related: 1 },
    ]);
    expect(plan.deferred).toBe(3);
  });

  it("allows only open reviews and unique, locally graded variants for unverified reviewed mistakes", () => {
    const plan = buildReviewSprint({
      cards: [], budgetSeconds: 900, now,
      mistakes: [
        mistake("open", { variantQuestionIds: ["shared"] }),
        mistake("shared", { status: "reviewed", variantQuestionIds: ["shared"] }),
        mistake("resolved", { status: "resolved" }),
        mistake("verified", { status: "reviewed", verifiedByAttemptId: "a", variantQuestionIds: ["a"] }),
        mistake("missing", { status: "reviewed", variantQuestionIds: ["missing"] }),
        mistake("rubric", { status: "reviewed", variantQuestionIds: ["proof"] }),
        mistake("foreign", { status: "reviewed", variantQuestionIds: ["x"] }),
        ...["reviewed", "duplicate"].map((id) => mistake(id, { status: "reviewed", variantQuestionIds: ["q"] })),
      ],
      variants: [
        variant("q"), variant("shared"), variant("a"), variant("proof", { kind: "proof" }),
        variant("x", { courseId: "other" }),
      ],
    });
    expect(plan.tasks.map((task) => task.id)).toEqual(["mistake:open", "practice:q"]);
    expect(plan.deferred).toBe(0);
  });

  it("keeps duration samples only and uses a median robust to pauses and broken local storage", () => {
    localStorage.clear();
    for (const seconds of [0, 125, 480, 90, Infinity, 7201]) recordPace("mistake", seconds);
    expect(readPace().mistake).toBe(125);
    expect(readPace().card).toBeUndefined();
    localStorage.setItem(localStorage.key(0)!, "not json");
    expect(readPace().mistake).toBeUndefined();
    localStorage.clear();
  });
});
