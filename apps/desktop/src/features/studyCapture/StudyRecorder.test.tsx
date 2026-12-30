import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getStudySettings, studyPulse, type StudyPulse } from "@/lib/profileIpc";
import { StudyRecorder, StudyStatus } from "./StudyRecorder";
import { useStudyArea, studyShortcut } from "./areas";

vi.mock("@/lib/profileIpc", () => ({ getStudySettings: vi.fn(), studyPulse: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (orig) => ({ ...await orig<object>(), isTauri: () => true }));

function Book({ waiting }: { waiting: boolean }) {
  const id = useStudyArea(waiting ? null : {
    kind: "read", materialId: "book", entityId: "book", courseId: "math",
  });
  return <section data-study-area={id} data-testid="page">Private contents</section>;
}

function Fixture({ waiting = false }) {
  return <><StudyRecorder /><StudyStatus /><Book waiting={waiting} /></>;
}

let pulses: StudyPulse[];
beforeEach(() => {
  pulses = [];
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.mocked(getStudySettings).mockResolvedValue({ enabled: true, idleSeconds: 300, startedAt: 1, timezone: "UTC", generation: 7 });
  vi.mocked(studyPulse).mockImplementation(async p => {
    pulses.push(p);
    return p.action === "start" || p.action === "beat";
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

it("ignores synthetic gestures, sends only IDs on a trusted shortcut, and closes when context is unavailable", async () => {
  const { rerender } = render(<Fixture />);
  await act(async () => {});
  const page = screen.getByTestId("page");
  const id = page.dataset.studyArea!;
  fireEvent.pointerDown(page);
  fireEvent.wheel(page);
  fireEvent.keyDown(page, { key: "secret" });
  await act(async () => {});
  expect(pulses).toEqual([]);
  await act(async () => studyShortcut({ isTrusted: true }, id));
  expect(pulses).toEqual([{
    action: "start", active: true, sessionId: expect.any(String), generation: 7,
    kind: "read", entityId: "book", materialId: "book", courseId: "math",
  }]);
  fireEvent.click(screen.getByRole("button"));
  await waitFor(() => expect(pulses.at(-1)?.action).toBe("pause"));
  fireEvent.click(screen.getByRole("button"));
  await waitFor(() => expect(pulses.at(-1)?.action).toBe("start"));
  rerender(<Fixture waiting />);
  await waitFor(() => expect(pulses.at(-1)?.action).toBe("end"));
  await act(async () => studyShortcut({ isTrusted: true }, id));
  expect(pulses).toHaveLength(4);
});

it("does not restart on window focus or accept input while automatic collection is off", async () => {
  render(<Fixture />);
  await act(async () => {});
  const id = screen.getByTestId("page").dataset.studyArea!;
  await act(async () => studyShortcut({ isTrusted: true }, id));
  fireEvent.blur(window);
  fireEvent.focus(window);
  await waitFor(() => expect(pulses.at(-1)?.action).toBe("pause"));
  vi.mocked(getStudySettings).mockResolvedValue({ enabled: false, idleSeconds: 300, startedAt: 1, timezone: "UTC", generation: 7 });
  await act(async () => { window.dispatchEvent(new Event("knowstar-study-settings")); });
  await act(async () => studyShortcut({ isTrusted: true }, id));
  expect(pulses.map(p => p.action)).toEqual(["start", "pause", "end"]);
});