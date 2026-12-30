import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/test/testUtils";
import * as ipc from "@/lib/profileIpc";
import { ProfilePage } from "./ProfilePage";

vi.mock("@/lib/profileIpc", () => ({
  getProfile: vi.fn(), updateProfile: vi.fn(), prepareAvatar: vi.fn(),
  getStudySettings: vi.fn(), updateStudySettings: vi.fn(),
  studySummary: vi.fn(), studyRecords: vi.fn(), previewStudyManual: vi.fn(),
  saveStudyManual: vi.fn(), deleteStudyRecord: vi.fn(), clearStudyRecords: vi.fn(),
  importStudyHistory: vi.fn(), exportStudyRecords: vi.fn(),
}));

const profile: ipc.LocalProfile = {
  workspaceId: "sandbox", nickname: "林", signature: "", avatar: "data:image/png;base64,iVBORw==",
  revision: 5, createdAt: 1, updatedAt: 1,
};
const settings: ipc.StudySettings = {
  enabled: true, generation: 4, idleSeconds: 300, timezone: "UTC", startedAt: Date.UTC(2024, 1, 28),
};
const course: ipc.StudyCourse = {
  courseId: "c", title: "图论", effectiveMs: 1000, activityCount: 6, deleted: false,
  mastery: null, completedTasks: 1, totalTasks: 2,
};
const day: ipc.StudyDay = {
  day: "2024-02-29", effectiveMs: 1000, autoMs: 0, manualRawMs: 1000, manualExclusiveMs: 1000,
  hasManual: true, coverage: "partial", activityCount: 6, timeLevel: 1, activityLevel: 3,
};
const summary: ipc.StudySummary = {
  today: day.day, timezone: "UTC", days: [day], courses: [course],
  effectiveMs: 1000, learningDays: 1, streak: 1, streakEnd: day.day, activityCount: 6,
  attempts: 1, reviews: 5, artifacts: 0, focuses: 0, notes: 0, metricVersion: 1,
};
const at = Date.UTC(2024, 1, 29, 10);
const manual: ipc.StudyRecord = {
  recordType: "segment", id: "m1", revision: 2, source: "user_reported", kind: "read",
  courseId: "c", courseTitle: "图论", materialId: null, entityId: null, entityType: null,
  startMs: at, endMs: at + 1800000, effectiveMs: 1200000, available: false, note: "纸笔自学",
};
const filter = { from: "2024-01-01", to: "2024-12-31", courseId: null };
const button = (name: string) => screen.getByRole("button", { name });
const dialog = () => within(screen.getByRole("dialog"));
const click = (name: string) => fireEvent.click(button(name));
const change = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

async function load() {
  renderWithProviders(<ProfilePage />, { route: "/profile" });
  await screen.findByText("林");
  return screen.findByLabelText(/^2024-02-29/);
}

describe("private study profile", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.UTC(2024, 1, 29, 14));
    vi.mocked(ipc.getProfile).mockResolvedValue(profile);
    vi.mocked(ipc.getStudySettings).mockResolvedValue(settings);
    vi.mocked(ipc.studySummary).mockResolvedValue(summary);
    vi.mocked(ipc.studyRecords).mockResolvedValue([]);
    vi.mocked(ipc.previewStudyManual).mockResolvedValue({ rawMs: 1800000, addedMs: 1200000, conflicts: [] });
    vi.mocked(ipc.saveStudyManual).mockResolvedValue("saved");
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.resetAllMocks();
  });

  it("shows assessed standalone work without inventing a linked course or study time", async () => {
    vi.mocked(ipc.studySummary).mockResolvedValue({
      ...summary, courses: [{ ...course, courseId: null, title: "", effectiveMs: 0, activityCount: 0, mastery: 0.73 }],
    });
    await load();
    expect(screen.getByText(/73%/)).toBeInTheDocument();
  });

  it("shows server levels, missing data and manual coverage; one tab stop navigates by day and week", async () => {
    const cell = await load();
    expect(cell).toHaveAttribute("data-level", "1");
    expect(cell).toHaveAccessibleName(/<1 分钟.*6 次活动.*部分覆盖.*补记/);
    expect(cell).toHaveAttribute("tabindex", "0");
    expect(screen.getByLabelText(/^2024-03-01/)).toBeDisabled();
    click("活动次数");
    expect(cell).toHaveAttribute("data-level", "3");
    act(() => cell.focus());
    expect(screen.getByRole("tooltip")).toHaveTextContent(day.day);
    fireEvent.keyDown(cell, { key: "ArrowLeft" });
    const earlier = screen.getByLabelText(/^2024-02-22/);
    expect(earlier).toHaveFocus();
    expect(earlier).toHaveAccessibleName(/未记录/);
    fireEvent.keyDown(earlier, { key: "ArrowUp" });
    expect(screen.getByLabelText(/^2024-02-21/)).toHaveFocus();
    fireEvent.click(earlier);
    expect(await screen.findByRole("dialog")).toHaveTextContent("2024-02-22");
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("distinguishes absent coverage, an observed zero, and historical activity without a clock", async () => {
    const zero = { ...day, effectiveMs: 0, manualExclusiveMs: 0, manualRawMs: 0, hasManual: false, timeLevel: 0 };
    vi.mocked(ipc.studySummary).mockResolvedValue({
      ...summary, days: [
        { ...zero, day: "2024-02-28", activityCount: 0, activityLevel: 0, coverage: "known" },
        zero,
      ], effectiveMs: 0, courses: [],
    });
    const cell = await load();
    expect(cell).toHaveAccessibleName(/时长未知.*6 次活动.*部分覆盖/);
    expect(screen.getByLabelText(/^2024-02-28/)).toHaveAccessibleName(/0 分钟.*0 次活动/);
    expect(screen.getByLabelText(/^2024-02-27/)).toHaveAccessibleName(/未记录/);
    expect(await screen.findByText(/此范围暂无学习记录/)).toBeVisible();
    expect(screen.queryByText("图论")).toBeNull();
  });

  it("starts midnight entries at zero and explains completely covered manual intervals", async () => {
    vi.setSystemTime(Date.UTC(2024, 1, 29, 0, 35));
    vi.mocked(ipc.previewStudyManual).mockResolvedValue({ rawMs: 2100000, conflicts: [], addedMs: 0 });
    await load();
    fireEvent.click(screen.getAllByRole("button", { name: "补记学习" })[0]);
    expect(screen.getByLabelText("开始时间")).toHaveValue("00:00");
    expect(screen.getByLabelText("结束时间")).toHaveValue("00:35");
    expect(await screen.findByText("该时段已记录")).toBeVisible();
    change("备注", "记".repeat(201));
    expect(button("保存补记")).toBeDisabled();
    click("取消");
    expect(ipc.saveStudyManual).not.toHaveBeenCalled();
  });

  it("confirms report timezone changes before recomputing the calendar", async () => {
    await load();
    const updated = { ...settings, timezone: "Asia/Shanghai" };
    vi.mocked(ipc.updateStudySettings).mockResolvedValue(updated);
    click("学习档案设置");
    change("报表时区", "Asia/Shanghai");
    click("保存设置");
    const confirm = screen.getByTestId("confirm-modal");
    expect(confirm).toHaveTextContent(/UTC.*Asia\/Shanghai.*重新划分/);
    expect(ipc.updateStudySettings).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(ipc.updateStudySettings).toHaveBeenCalledWith(updated));
    await waitFor(() => expect(vi.mocked(ipc.studySummary).mock.calls.length).toBeGreaterThan(1));
  });

  it("keeps a deleted course selected across years without reusing its past totals or changing clear scope", async () => {
    const archived = { ...course, deleted: true };
    vi.mocked(ipc.studySummary).mockImplementation(async range => range.from === "2024-01-01"
      ? { ...summary, courses: [archived] }
      : { ...summary, courses: [], days: [], effectiveMs: 0, activityCount: 0, learningDays: 0 });
    await load();
    change("课程筛选", "c");
    change("年份", "2023");
    await screen.findByLabelText(/^2023-12-31/);
    const selector = screen.getByLabelText("课程筛选");
    expect(selector).toHaveValue("c");
    expect(selector).toHaveDisplayValue("图论（已删除课程）");
    expect(screen.getByText("暂无已记录的投入")).toBeVisible();
    const range = { from: "2023-01-01", to: "2023-12-31", courseId: "c" };
    click("导出记录");
    expect(screen.getByRole("dialog")).toHaveTextContent("2023 · 图论（已删除课程）");
    click("选择保存位置");
    await waitFor(() => expect(ipc.exportStudyRecords).toHaveBeenCalledWith(range, "csv", false, 4));
    await waitFor(() => expect(button("取消")).toBeEnabled());
    click("取消");
    vi.mocked(ipc.clearStudyRecords).mockResolvedValue(0);
    click("学习档案设置");
    click("清除筛选范围内的记录");
    expect(screen.getByTestId("confirm-modal")).toHaveTextContent("2023 · 图论（已删除课程）");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(ipc.clearStudyRecords).toHaveBeenCalledWith(range, 4));
  });

  it("applies identical year and course scope to totals, timeline and private exports", async () => {
    await load();
    expect(ipc.studySummary).toHaveBeenCalledWith(filter);
    change("课程筛选", "c");
    await waitFor(() => expect(ipc.studySummary).toHaveBeenCalledWith({ ...filter, courseId: "c" }));
    change("年份", "2023");
    const past = { from: "2023-01-01", to: "2023-12-31", courseId: "c" };
    await waitFor(() => expect(ipc.studyRecords).toHaveBeenCalledWith(past, 0, expect.any(Number)));
    expect(ipc.studySummary).toHaveBeenCalledWith(past);
    vi.mocked(ipc.exportStudyRecords).mockResolvedValue(true);
    click("导出记录");
    change("导出格式", "json");
    click("选择保存位置");
    await waitFor(() => expect(ipc.exportStudyRecords).toHaveBeenCalledWith(past, "json", false, 4));
  });

  it("isolates avatar drafts, rejects bad files and preserves failed edits with revision", async () => {
    await load();
    click("编辑资料");
    change("昵称", "  新昵称   ");
    click("恢复默认头像");
    click("取消");
    expect(ipc.updateProfile).not.toHaveBeenCalled();
    click("编辑资料");
    expect(screen.getByLabelText("昵称")).toHaveValue("林");
    const avatar = screen.getByLabelText("选择本地头像");
    fireEvent.change(avatar, { target: { files: [new File(["<svg/>"], "x.svg", { type: "image/svg+xml" })] } });
    expect(await screen.findByRole("alert")).toHaveTextContent("PNG");
    expect(ipc.prepareAvatar).not.toHaveBeenCalled();
    vi.mocked(ipc.prepareAvatar).mockResolvedValue("data:image/png;base64,AQ==");
    fireEvent.change(avatar, { target: { files: [new File(["a"], "x.png", { type: "image/png" })] } });
    await waitFor(() => expect(dialog().getByRole("img")).toHaveAttribute("src", "data:image/png;base64,AQ=="));
    change("昵称", "林".repeat(25));
    expect(button("保存资料")).toBeDisabled();
    change("昵称", "  新昵称  ");
    vi.mocked(ipc.updateProfile).mockRejectedValueOnce({ code: "study_stale" });
    click("保存资料");
    expect(await screen.findByRole("alert")).toHaveTextContent("更新");
    expect(ipc.updateProfile).toHaveBeenCalledWith({
      nickname: "新昵称", signature: "", avatar: "data:image/png;base64,AQ==", expectedRevision: 5, generation: 4,
    });
    expect(screen.getByLabelText("昵称")).toHaveValue("  新昵称  ");
    vi.mocked(ipc.updateProfile).mockResolvedValue({ ...profile, nickname: "新昵称", avatar: null, revision: 6 });
    click("恢复默认头像");
    click("保存资料");
    expect(await screen.findByText("新昵称")).toBeVisible();
    expect(screen.getByRole("img")).toHaveAttribute("src", "/logo.svg");
  });

  it("blocks invalid and conflicting intervals, keeps typed notes on failure and retries idempotently", async () => {
    await load();
    fireEvent.click(screen.getAllByRole("button", { name: "补记学习" })[0]);
    change("开始时间", "11:00");
    change("结束时间", "10:00");
    expect(button("保存补记")).toBeDisabled();
    vi.mocked(ipc.previewStudyManual).mockResolvedValueOnce({
      rawMs: 1800000, addedMs: 0,
      conflicts: [{ courseTitle: "图论", courseId: "c", startMs: at, endMs: at + 600000 }],
    });
    change("开始时间", "09:00");
    change("结束时间", "10:30");
    expect(await screen.findByRole("alert")).toHaveTextContent(/图论.*10:00.*10:10/);
    expect(button("保存补记")).toBeDisabled();
    change("开始时间", "09:30");
    change("结束时间", "10:00");
    change("备注", "手写");
    expect(await screen.findByText(/预计新增.*20 分钟/)).toBeVisible();
    vi.mocked(ipc.saveStudyManual).mockRejectedValueOnce({ code: "study_stale" });
    click("保存补记");
    expect(await screen.findByRole("alert")).toHaveTextContent("更新");
    expect(screen.getByLabelText("备注")).toHaveValue("手写");
    await waitFor(() => expect(button("保存补记")).toBeEnabled());
    click("保存补记");
    await waitFor(() => expect(ipc.saveStudyManual).toHaveBeenCalledTimes(2));
    const calls = vi.mocked(ipc.saveStudyManual).mock.calls;
    expect(calls[1]).toEqual(calls[0]);
    expect(calls[0][0]).toMatchObject({ day: day.day, courseId: null, note: "手写", timezone: "UTC", start: "09:30", end: "10:00" });
    expect(calls[0][0].clientRequestId).toBeTruthy();
    expect(calls[0][1]).toBe(4);
    await waitFor(() => expect(ipc.studyRecords).toHaveBeenCalledWith(
      { from: day.day, to: day.day, courseId: null }, 0, expect.any(Number)));
  });

  it("links only available records and edits a manual interval with its original revision", async () => {
    const cell = await load();
    const read = { ...manual, id: "s", source: "auto", note: null, materialId: "doc 1", entityType: "material", entityId: "doc 1" };
    vi.mocked(ipc.studyRecords).mockResolvedValue([manual, { ...read, available: true }, { ...read, id: "lost" }]);
    fireEvent.click(cell);
    const details = dialog();
    expect(await details.findByText("纸笔自学")).toBeVisible();
    expect(details.getByRole("link")).toHaveAttribute("href", "/reader/doc%201");
    expect(details.getByText("关联对象已失效")).toBeVisible();
    fireEvent.click(details.getByText("编辑"));
    expect(screen.getByLabelText("结束时间")).toHaveValue("10:30");
    change("备注", "更正");
    await waitFor(() => expect(button("保存补记")).toBeEnabled());
    click("保存补记");
    await waitFor(() => expect(ipc.saveStudyManual).toHaveBeenCalledWith(
      expect.objectContaining({ id: "m1", expectedRevision: 2, note: "更正" }), 4,
    ));
  });

  it("never deletes a record until the matching confirmation is accepted", async () => {
    const cell = await load();
    vi.mocked(ipc.studyRecords).mockResolvedValue([manual]);
    fireEvent.click(cell);
    fireEvent.click(await dialog().findByText("删除"));
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    expect(ipc.deleteStudyRecord).not.toHaveBeenCalled();
    fireEvent.click(dialog().getByText("删除"));
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(ipc.deleteStudyRecord).toHaveBeenCalledWith(
      { recordType: "segment", id: "m1", expectedRevision: 2 }, 4,
    ));
  });

  it("can pause capture independently, opt into history import and clear just this filter", async () => {
    await load();
    vi.mocked(ipc.updateStudySettings).mockResolvedValue({ ...settings, enabled: false });
    vi.mocked(ipc.importStudyHistory).mockResolvedValue(2);
    vi.mocked(ipc.clearStudyRecords).mockResolvedValue(1);
    click("学习档案设置");
    fireEvent.click(screen.getByRole("switch", { name: "自动采集学习活动" }));
    await waitFor(() => expect(ipc.updateStudySettings).toHaveBeenCalledWith({ ...settings, enabled: false }));
    await waitFor(() => expect(screen.getByRole("switch")).not.toBeChecked());
    click("导入已有学习活动");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(ipc.importStudyHistory).toHaveBeenCalledWith(4));
    await waitFor(() => expect(button("清除筛选范围内的记录")).toBeEnabled());
    click("清除筛选范围内的记录");
    expect(ipc.clearStudyRecords).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(ipc.clearStudyRecords).toHaveBeenCalledWith(filter, 4));
  });
});
