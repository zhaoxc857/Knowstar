import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getSandboxArtifactUrl } from "@/lib/ipc";
import { SandboxFrame } from "./SandboxFrame";

describe("SandboxFrame security & postMessage bridge", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    document.documentElement.classList.remove("dark");
  });

  it("renders iframe with strict sandbox=\"allow-scripts\" (no allow-same-origin, allow-top-navigation, allow-popups, or srcdoc)", () => {
    render(<SandboxFrame artifactId="art_sec_1" title="Sandbox Test" />);

    const iframe = screen.getByTestId("sandbox-frame") as HTMLIFrameElement;
    expect(iframe.tagName).toBe("IFRAME");
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-same-origin");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-top-navigation");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-popups");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-forms");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-modals");
    expect(iframe.hasAttribute("srcdoc")).toBe(false);
    expect(iframe.getAttribute("src")).toBe(getSandboxArtifactUrl("art_sec_1"));
  });

  it("validates postMessage strictly (rejects wrong source, artifactId, oversize/empty message, non-plain payload)", () => {
    const onRuntimeError = vi.fn();
    render(<SandboxFrame artifactId="art_sec_2" onRuntimeError={onRuntimeError} />);

    const iframe = screen.getByTestId("sandbox-frame") as HTMLIFrameElement;
    const mockFrameWindow = { postMessage: vi.fn() } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", {
      value: mockFrameWindow,
      configurable: true,
    });

    const dispatchMsg = (
      data: unknown,
      source: MessageEventSource | null,
      origin = "null",
    ) => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data,
          source,
          origin,
        }),
      );
    };

    // Wrong event.origin (must be opaque "null" origin from allow-scripts sandbox)
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "From non-null origin",
      },
      mockFrameWindow,
      "https://evil.com",
    );
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "From empty origin",
      },
      mockFrameWindow,
      "",
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Wrong event.source
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "From wrong source",
      },
      window,
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Non-plain object
    dispatchMsg(["not-an-object"], mockFrameWindow);
    dispatchMsg(null, mockFrameWindow);
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Wrong payload.source
    dispatchMsg(
      {
        source: "evil-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "Wrong source field",
      },
      mockFrameWindow,
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Wrong type
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "other-event",
        artifactId: "art_sec_2",
        message: "Wrong type",
      },
      mockFrameWindow,
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Wrong artifactId
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_other",
        message: "Wrong artifact",
      },
      mockFrameWindow,
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Empty message & > 512 char message
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "",
      },
      mockFrameWindow,
    );
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "x".repeat(513),
      },
      mockFrameWindow,
    );
    expect(onRuntimeError).not.toHaveBeenCalled();

    // Valid runtime-error payload
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "ReferenceError: Chart is not defined",
        line: 42,
        col: 7,
        stack: "at line 42",
      },
      mockFrameWindow,
    );
    expect(onRuntimeError).toHaveBeenCalledTimes(1);
    expect(onRuntimeError).toHaveBeenCalledWith({
      artifactId: "art_sec_2",
      message: "ReferenceError: Chart is not defined",
      line: 42,
      col: 7,
      stack: "at line 42",
    });

    // Oversized stack is capped at <= 2048 chars
    onRuntimeError.mockClear();
    dispatchMsg(
      {
        source: "knowstar-sandbox",
        type: "runtime-error",
        artifactId: "art_sec_2",
        message: "Overflow stack test",
        line: 1,
        col: 1,
        stack: "x".repeat(100_000),
      },
      mockFrameWindow,
      "null",
    );
    expect(onRuntimeError).toHaveBeenCalledTimes(1);
    const cappedPayload = onRuntimeError.mock.calls[0][0];
    expect(cappedPayload.stack).not.toBeNull();
    expect(cappedPayload.stack!.length).toBeLessThanOrEqual(2048);
  });

  it("posts knowstar-host set-theme message on iframe load and theme changes", () => {
    const { rerender } = render(<SandboxFrame artifactId="art_sec_3" theme="light" />);
    const iframe = screen.getByTestId("sandbox-frame") as HTMLIFrameElement;
    const postMessageSpy = vi.fn();
    Object.defineProperty(iframe, "contentWindow", {
      value: { postMessage: postMessageSpy },
      configurable: true,
    });

    fireEvent.load(iframe);
    expect(postMessageSpy).toHaveBeenCalledWith(
      { source: "knowstar-host", type: "set-theme", theme: "light" },
      "*",
    );

    rerender(<SandboxFrame artifactId="art_sec_3" theme="dark" />);
    expect(postMessageSpy).toHaveBeenLastCalledWith(
      { source: "knowstar-host", type: "set-theme", theme: "dark" },
      "*",
    );
  });
});
