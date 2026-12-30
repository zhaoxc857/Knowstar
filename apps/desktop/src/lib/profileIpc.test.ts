import { beforeEach, describe, expect, it, vi } from "vitest";
import { invokeCommand } from "./invoke";
import { getProfile, getStudySettings, studySummary, studyRecords, updateStudySettings } from "./profileIpc";

vi.mock("./invoke", () => ({ invokeCommand: vi.fn() }));
const ipc = vi.mocked(invokeCommand);
const filter = { from: "2024-01-01", to: "2024-12-31", courseId: "" };

describe("private workspace profile boundary", () => {
  beforeEach(() => ipc.mockReset());
  it("rejects remote avatars even on an otherwise valid profile", async () => {
    const identity = { workspaceId: "id", nickname: "Ada", signature: "", avatar: null, revision: 1, createdAt: 10, updatedAt: 10 };
    ipc.mockResolvedValueOnce(identity).mockResolvedValueOnce({ ...identity, avatar: "https://invalid.example/" });
    await expect(getProfile()).resolves.toEqual(identity);
    await expect(getProfile()).rejects.toThrow();
  });
  it("accepts a complete workspace lease and signals only after a successful settings save", async () => {
    const setting = { generation: 2, enabled: false, startedAt: 10, timezone: "UTC", idleSeconds: 300 };
    ipc.mockResolvedValueOnce(setting).mockRejectedValueOnce(new Error("stale")).mockResolvedValueOnce(setting);
    const signal = vi.fn();
    window.addEventListener("knowstar-study-settings", signal);
    try {
      expect(await getStudySettings()).toEqual(setting);
      await expect(updateStudySettings(setting)).rejects.toThrow();
      expect(signal).not.toHaveBeenCalled();
      await updateStudySettings(setting);
      expect(signal).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("knowstar-study-settings", signal);
    }
  });
  it("preserves unclassified filter, rejects incomplete records and invalid totals", async () => {
    ipc.mockResolvedValueOnce([]).mockResolvedValueOnce([{kind:"read"}]).mockResolvedValueOnce({ days:[], effectiveMs:-1 });
    expect(await studyRecords(filter,0,50)).toEqual([]);
    expect(ipc).toHaveBeenCalledWith("study_activity_records", { filter, offset:0, limit:50 });
    await expect(studyRecords(filter,0,50)).rejects.toThrow();
    await expect(studySummary(filter)).rejects.toThrow();
  });
});

describe("private study report boundaries", () => {
  beforeEach(() => ipc.mockReset());
  it("rejects incomplete growth, invalid mastery and malformed goals", async () => {
    const { studyGrowth, getStudyGoals, studyGoalProgress } = await import("./profileIpc");
    ipc.mockResolvedValueOnce([{ mastery: 1.5 }]).mockResolvedValueOnce({ enabled: true })
      .mockResolvedValueOnce({ badges: ["five_days"], effectiveMs: -1 });
    await expect(studyGrowth(filter)).rejects.toThrow();
    await expect(getStudyGoals()).rejects.toThrow();
    await expect(studyGoalProgress(filter)).rejects.toThrow();
  });
  it("honors a cancelled HTML export without sending notes, profile or bitmap", async () => {
    const { exportStudyReport } = await import("./profileIpc");
    ipc.mockResolvedValueOnce(false);
    expect(await exportStudyReport(filter,"html","zh-CN",1)).toBe(false);
    expect(ipc).toHaveBeenCalledWith("study_report_export", {
      filter, format: "html", language: "zh-CN", generation: 1, png: null,
    });
  });
});
