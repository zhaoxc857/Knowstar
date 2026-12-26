import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { firstUnsavedMaterial, flushNotes } from "./noteSession";
import { QuickNoteExitGuard } from "./QuickNoteExitGuard";

const onCloseRequested = vi.hoisted(() =>
  vi.fn<(handle: (event: { preventDefault(): void }) => Promise<void>) => Promise<() => void>>(),
);
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ onCloseRequested }) }));
vi.mock("./noteSession", () => ({ firstUnsavedMaterial: vi.fn(), flushNotes: vi.fn() }));

afterEach(() => {
  window.location.hash = "";
  vi.resetAllMocks();
});

it("waits for a single flush on repeated close requests and allows a saved note to close", async () => {
  const unlisten = vi.fn();
  onCloseRequested.mockResolvedValue(unlisten);
  let finish!: (ok: boolean) => void;
  vi.mocked(flushNotes).mockReturnValue(new Promise(resolve => { finish = resolve; }));
  const { unmount } = render(<QuickNoteExitGuard />);
  const close = onCloseRequested.mock.calls[0][0];
  const first = { preventDefault: vi.fn() };
  const second = { preventDefault: vi.fn() };
  const pending = close(first);
  await close(second);
  expect(second.preventDefault).toHaveBeenCalled();
  expect(flushNotes).toHaveBeenCalledTimes(1);
  finish(true);
  await pending;
  expect(first.preventDefault).not.toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
  unmount();
  await Promise.resolve();
  expect(unlisten).toHaveBeenCalledOnce();
});

it("stays on the reader when cancelled and opens the unsaved draft only on confirmation", async () => {
  onCloseRequested.mockResolvedValue(vi.fn());
  vi.mocked(flushNotes).mockResolvedValue(false);
  vi.mocked(firstUnsavedMaterial).mockReturnValue("lecture&A");
  window.location.hash = "/reader/lecture";
  render(<QuickNoteExitGuard />);
  const close = onCloseRequested.mock.calls[0][0];
  const event = { preventDefault: vi.fn() };
  await act(() => close(event));
  expect(event.preventDefault).toHaveBeenCalledOnce();
  expect(screen.getByRole("dialog")).toHaveTextContent("已暂停退出");
  fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(window.location.hash).toBe("#/reader/lecture");
  await act(() => close(event));
  expect(event.preventDefault).toHaveBeenCalledTimes(2);
  fireEvent.click(screen.getByRole("button", { name: "打开草稿" }));
  expect(window.location.hash).toBe("#/notes?material=lecture%26A");
  expect(screen.queryByRole("dialog")).toBeNull();
});
