import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { renderWithProviders } from "@/test/testUtils";
import * as api from "@/lib/profileIpc";
import { ProfilePage } from "./ProfilePage";

vi.mock("@/lib/profileIpc", () => ({
  getProfile: vi.fn(), getStudySettings: vi.fn(), studySummary: vi.fn(), studyRecords: vi.fn(),
  studyGrowth: vi.fn(), getStudyGoals: vi.fn(), saveStudyGoals: vi.fn(), studyGoalProgress: vi.fn(),
  exportStudyReport: vi.fn(), exportStudyRecords: vi.fn(),
}));

const course = {
  courseId: "graph", title: "图论", deleted: false, effectiveMs: 1800000, activityCount: 3,
  completedTasks: 0, totalTasks: 0, mastery: 0.73,
};
const growth = {
  courseId: "graph", courseTitle: "图论", kpId: null, kpTitle: null, mastery: 0.73, evidence: 6,
  previousEvidence: 2, mistakes: 2, previousMistakes: 4, reviews: 3, previousReviews: 1,
};
const goals = { enabled: false, achievements: false, weeklyMinutes: 150, weeklyDays: 3 };
const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
const change = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const filter = { courseId: "graph", from: "2024-02-26", to: "2024-02-29" };

async function open() {
  renderWithProviders(<ProfilePage />, { route: "/profile" });
  await screen.findByText("林");
  expect(api.studyGrowth).not.toHaveBeenCalled();
  change("课程筛选", "graph");
  click("成长报告");
  await screen.findByText("73%");
}

describe("local growth reports", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.UTC(2024, 1, 29, 12));
    vi.mocked(api.getStudySettings).mockResolvedValue({
      enabled: true, generation: 4, idleSeconds: 300, timezone: "UTC", startedAt: 0,
    });
    vi.mocked(api.getProfile).mockResolvedValue({
      workspaceId: "sandbox", nickname: "林", signature: "", avatar: null,
      revision: 1, createdAt: 0, updatedAt: 0,
    });
    vi.mocked(api.studyRecords).mockResolvedValue([]);
    vi.mocked(api.studySummary).mockResolvedValue({
      today: filter.to, timezone: "UTC", courses: [course], days: [
        { day: filter.to, effectiveMs: 1800000, autoMs: 1800000, manualExclusiveMs: 0, manualRawMs: 0,
          hasManual: false, coverage: "partial", activityCount: 3, timeLevel: 2, activityLevel: 2 },
      ], effectiveMs: 1800000, learningDays: 1, streak: 1, streakEnd: filter.to, activityCount: 3,
      attempts: 2, reviews: 1, focuses: 0, notes: 0, artifacts: 0, metricVersion: 1,
    });
    vi.mocked(api.studyGrowth).mockResolvedValue([growth,
      { ...growth, kpId: "p", kpTitle: "欧拉路径", mastery: null }]);
    vi.mocked(api.getStudyGoals).mockResolvedValue(goals);
    vi.mocked(api.studyGoalProgress).mockResolvedValue({
      weekStart: filter.from, weekEnd: "2024-03-03", effectiveMs: 1800000, learningDays: 1, badges: ["first_day"],
    });
    vi.mocked(api.exportStudyReport).mockResolvedValue(true);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.resetAllMocks();
  });

  it("inherits the selected course, distinguishes unassessed KPs and returns to the dashboard", async () => {
    await open();
    expect(api.studySummary).toHaveBeenCalledWith(filter);
    expect(api.studyGrowth).toHaveBeenCalledWith(filter);
    expect(screen.getByText("2 → 6")).toBeVisible();
    expect(screen.getByText("4 → 2")).toBeVisible();
    click("知识点");
    expect(screen.getByText("欧拉路径")).toBeVisible();
    expect(screen.getByText("未评估")).toBeVisible();
    expect(screen.queryByText("73%")).toBeNull();
    click("返回个人主页");
    expect(await screen.findByText("林")).toBeVisible();
    expect(screen.getByLabelText("课程筛选")).toHaveValue("graph");
  });

  it("does not claim a zero duration when only historical activity is known", async () => {
    vi.mocked(api.studySummary).mockResolvedValue({
      today: filter.to, timezone: "UTC", courses: [course], days: [
        { day: filter.to, effectiveMs: 0, autoMs: 0, manualExclusiveMs: 0, manualRawMs: 0,
          hasManual: false, coverage: "partial", activityCount: 1, timeLevel: 0, activityLevel: 1 },
      ], effectiveMs: 0, learningDays: 1, streak: 1, streakEnd: filter.to, activityCount: 1,
      attempts: 1, reviews: 0, focuses: 0, notes: 0, artifacts: 0, metricVersion: 1,
    });
    await open();
    expect(await screen.findByText(/时长未知/)).toBeVisible();
    expect(screen.queryByText(/学习 0 分钟/)).toBeNull();
  });

  it("includes period-only deleted courses and keeps their selected names and IDs after changing periods", async () => {
    const archived = { ...course, courseId: "past", title: "组合数学", deleted: true };
    vi.mocked(api.studySummary).mockImplementation(async range => ({
      today: filter.to, timezone: "UTC", courses: range.from === "2023-02-01" ? [course, archived] : [course],
      days: [], effectiveMs: 0, learningDays: 0, streak: 0, streakEnd: filter.to, activityCount: 0,
      attempts: 0, reviews: 0, focuses: 0, notes: 0, artifacts: 0, metricVersion: 1,
    }));
    await open();
    click("月报");
    change("报告日期", "2023-02-10");
    await screen.findByRole("option", { name: "组合数学（已删除课程）" });
    change("课程筛选", "past");
    click("下一期");
    const march = { from: "2023-03-01", to: "2023-03-31", courseId: "past" };
    await waitFor(() => expect(api.studySummary).toHaveBeenCalledWith(march));
    await screen.findByRole("button", { name: "导出记录" });
    const selector = screen.getByLabelText("课程筛选");
    expect(selector).toHaveValue("past");
    expect(selector).toHaveDisplayValue("组合数学（已删除课程）");
    click("导出记录");
    expect(screen.getByRole("dialog")).toHaveTextContent("2023-03-01 – 2023-03-31 · 组合数学（已删除课程）");
    click("选择保存位置");
    await waitFor(() => expect(api.exportStudyRecords).toHaveBeenCalledWith(march, "csv", false, 4));
  });

  it("exports the chosen date range and course in each format and blocks invalid intervals", async () => {
    await open();
    click("月报");
    await waitFor(() => expect(api.studyGrowth).toHaveBeenCalledWith({ ...filter, from: "2024-02-01" }));
    click("年度回顾");
    await waitFor(() => expect(api.studyGrowth).toHaveBeenCalledWith({ ...filter, from: "2024-01-01" }));
    click("自定义");
    change("开始日期", "2023-01-01");
    expect(screen.getByRole("alert")).toHaveTextContent("366");
    expect(screen.queryByText("导出图片")).toBeNull();
    change("开始日期", "2024-02-22");
    change("课程筛选", "");
    const selection = { from: "2024-02-22", to: filter.to, courseId: "" };
    await waitFor(() => expect(api.studyGrowth).toHaveBeenCalledWith(selection));
    fireEvent.click(await screen.findByRole("button", { name: "导出图片" }));
    await waitFor(() => expect(api.exportStudyReport).toHaveBeenCalledWith(selection, "png", "zh-CN", 4));
    await waitFor(() => expect(button("导出报告")).toBeEnabled());
    click("导出报告");
    await waitFor(() => expect(api.exportStudyReport).toHaveBeenCalledWith(selection, "html", "zh-CN", 4));
    await waitFor(() => expect(button("导出记录")).toBeEnabled());
    click("导出记录");
    click("选择保存位置");
    await waitFor(() => expect(api.exportStudyRecords).toHaveBeenCalledWith(selection, "csv", false, 4));
  });

  it("keeps goals and achievements off until enabled and scopes progress to the chosen week", async () => {
    await open();
    expect(api.studyGoalProgress).not.toHaveBeenCalled();
    click("目标与成就");
    const form = within(screen.getByRole("dialog"));
    fireEvent.click(form.getByLabelText("启用每周目标"));
    fireEvent.click(form.getByLabelText("显示成就"));
    change("每周分钟数", "2");
    expect(button("保存")).toBeDisabled();
    change("每周分钟数", "60");
    const next = { ...goals, enabled: true, achievements: true, weeklyMinutes: 60 };
    vi.mocked(api.saveStudyGoals).mockResolvedValue(next);
    click("保存");
    await waitFor(() => expect(api.saveStudyGoals).toHaveBeenCalledWith(next, 4));
    expect(await screen.findByText("首个学习日")).toBeVisible();
    expect(api.studyGoalProgress).toHaveBeenCalledWith(filter);
    expect(screen.getByText(/2024-02-26.*2024-03-03/)).toBeVisible();
    expect(screen.queryByText("五个学习日")).toBeNull();
  });
});
