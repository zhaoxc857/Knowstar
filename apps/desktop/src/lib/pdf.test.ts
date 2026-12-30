import { afterEach, expect, it, vi } from "vitest";
import { loadPdfDocument } from "./pdf";

const { getDocument } = vi.hoisted(() => ({ getDocument: vi.fn() }));
vi.mock("./pdfRuntime", () => ({ getDocument }));

afterEach(() => {
  vi.useRealTimers();
  getDocument.mockReset();
});

it("does not start a worker for a preview closed before the lazy import finishes", async () => {
  const load = loadPdfDocument({ url: "ks-material://localhost/old" });
  const result = expect(load.promise).rejects.toMatchObject({ name: "AbortError" });
  await load.destroy();
  await result;
  expect(getDocument).not.toHaveBeenCalled();
});

it.each(["range", "bytes"])("lets an opening %s document settle before terminating its worker once", async mode => {
  const destroy = vi.fn().mockResolvedValue(undefined);
  let open!: () => void;
  const promise = new Promise(resolve => { open = () => resolve({ numPages: 4 }); });
  getDocument.mockReturnValue({ promise, destroy });
  const load = mode === "bytes"
    ? loadPdfDocument(new Uint8Array([37, 80, 68, 70]))
    : loadPdfDocument({ url: "ks-material://localhost/slide" });
  await vi.waitFor(() => expect(getDocument).toHaveBeenCalledOnce());
  const result = expect(load.promise).rejects.toMatchObject({ name: "AbortError" });
  const first = load.destroy();
  const second = load.destroy();
  expect(destroy).not.toHaveBeenCalled();
  open();
  await Promise.all([first, second, result]);
  expect(destroy).toHaveBeenCalledOnce();
});

it("releases a stalled worker even if a cancelled document never opens", async () => {
  const destroy = vi.fn().mockResolvedValue(undefined);
  getDocument.mockReturnValue({ promise: new Promise(() => {}), destroy });
  const load = loadPdfDocument({ url: "ks-material://localhost/stalled" });
  await vi.waitFor(() => expect(getDocument).toHaveBeenCalledOnce());
  vi.useFakeTimers();
  const closing = load.destroy();
  await vi.advanceTimersByTimeAsync(5_000);
  await closing;
  expect(destroy).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});
