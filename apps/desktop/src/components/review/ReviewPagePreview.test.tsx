import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import "@/i18n";
import { ReviewPagePreview } from "./ReviewPagePreview";

const open = vi.hoisted(() => vi.fn());
vi.mock("@/lib/pdf", () => ({ loadPdfDocument: open }));
afterEach(() => { open.mockReset(); });

function preview(page: number, materialId = "file") {
  return <ReviewPagePreview materialId={materialId} page={page} count={6}
    name={"slide " + page} fallback={<span>fallback</span>} />;
}

function slide(promise = Promise.resolve()) {
  const cancel = vi.fn();
  const cleanup = vi.fn();
  const render = vi.fn(() => ({ cancel, promise }));
  return { render, cancel, cleanup, getViewport: () => ({ width: 640, height: 480 }) };
}

it("keeps the newest slide visible when a cancelled paint fails late", async () => {
  let fail!: (error: Error) => void;
  const old = slide(new Promise<void>((_, reject) => { fail = reject; }));
  const next = slide();
  const destroy = vi.fn().mockResolvedValue(undefined);
  const getPage = vi.fn().mockResolvedValueOnce(old).mockResolvedValueOnce(next);
  open.mockReturnValue({ promise: Promise.resolve({ numPages: 6, getPage }), destroy });
  const { rerender, unmount } = render(preview(2));
  await waitFor(() => expect(old.render).toHaveBeenCalledOnce());
  rerender(preview(5));
  const current = await screen.findByRole("img", { name: "slide 5" });
  expect(old.cancel).toHaveBeenCalledOnce();
  expect(old.cleanup).toHaveBeenCalledOnce();
  await act(async () => fail(new Error("paint cancelled")));
  expect(current).toBeVisible();
  expect(screen.queryByText("fallback")).toBeNull();
  expect(open).toHaveBeenCalledOnce();
  expect(destroy).not.toHaveBeenCalled();
  unmount();
  expect(destroy).toHaveBeenCalledOnce();
});

it("discards a failed open and uses a fresh worker on the next page or file", async () => {
  const failed = vi.fn().mockResolvedValue(undefined);
  const destroy = vi.fn().mockResolvedValue(undefined);
  const getPage = vi.fn().mockResolvedValue(slide());
  open.mockImplementationOnce(() => ({ promise: Promise.reject(new Error("read failed")), destroy: failed }))
    .mockReturnValue({ promise: Promise.resolve({ numPages: 6, getPage }), destroy });
  const { rerender } = render(preview(1));
  await screen.findByText("fallback");
  expect(failed).toHaveBeenCalledOnce();
  rerender(preview(2));
  await screen.findByRole("img", { name: "slide 2" });
  rerender(preview(5, "other"));
  await screen.findByRole("img", { name: "slide 5" });
  expect(open).toHaveBeenCalledTimes(3);
  expect(destroy).toHaveBeenCalledOnce();
  expect(getPage.mock.calls).toEqual([[2], [5]]);
});
