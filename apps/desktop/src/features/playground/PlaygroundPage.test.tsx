import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type AppSettings, type ChatEvent } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { PlaygroundPage } from "./PlaygroundPage";

const SETTINGS_WITH_MAIN: AppSettings = {
  uiLang: "en-US",
  outputLang: null,
  theme: "system",
  roles: {
    main: { providerId: "p1", model: "deepseek-chat" },
  },
};

describe("PlaygroundPage", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("aligns avatar with self-start, batches 50ms stream deltas, scrolls into view, and cancels active stream on Clear", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const scrollIntoViewMock = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoViewMock;

    let streamCallback: ((e: ChatEvent) => void) | null = null;
    vi.spyOn(api, "chatStart").mockImplementation(async (_role, _messages, onEvent) => {
      streamCallback = onEvent;
      return "stream-pg-1";
    });
    const cancelSpy = vi.spyOn(api, "chatCancel").mockResolvedValue();

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground",
      path: "/playground",
    });

    const input = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(input, { target: { value: "Explain eigenvalues" } });
    fireEvent.click(screen.getByRole("button", { name: /Send|发送/ }));

    const userBubble = await screen.findByText("Explain eigenvalues");
    const row = userBubble.closest("div.flex.gap-3");
    expect(row?.firstElementChild).toHaveClass("self-start");

    await waitFor(() => expect(streamCallback).not.toBeNull());

    // Emit several deltas synchronously; they batch within 50ms and flush together
    act(() => {
      streamCallback?.({ type: "delta", content: "Hello " });
      streamCallback?.({ type: "delta", content: "batched " });
      streamCallback?.({ type: "delta", content: "world" });
    });

    await waitFor(() => expect(screen.getByText("Hello batched world")).toBeInTheDocument());
    expect(scrollIntoViewMock).toHaveBeenCalled();

    // Clear mid-stream cancels active stream, ignores late deltas, and restores Send
    const clearBtn = screen.getByTitle(/Clear chat|清空对话/);
    fireEvent.click(clearBtn);

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("stream-pg-1"));
    expect(screen.queryByText("Hello batched world")).toBeNull();
    expect(screen.getByRole("button", { name: /Send|发送/ })).toBeInTheDocument();

    // Late delta from cleared stream must be ignored
    act(() => {
      streamCallback?.({ type: "delta", content: "Zombie token" });
    });
    await new Promise((r) => setTimeout(r, 70));
    expect(screen.queryByText(/Zombie token/)).toBeNull();
  });

  it("flushes pending deltas immediately upon done event", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    Element.prototype.scrollIntoView = vi.fn();

    let streamCallback: ((e: ChatEvent) => void) | null = null;
    vi.spyOn(api, "chatStart").mockImplementation(async (_role, _messages, onEvent) => {
      streamCallback = onEvent;
      return "stream-pg-2";
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground",
      path: "/playground",
    });

    const input = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(input, { target: { value: "Quick flush" } });
    fireEvent.click(screen.getByRole("button", { name: /Send|发送/ }));

    await waitFor(() => expect(streamCallback).not.toBeNull());

    act(() => {
      streamCallback?.({ type: "delta", content: "Immediate " });
      streamCallback?.({ type: "delta", content: "final" });
      streamCallback?.({
        type: "done",
        usage: { promptTokens: 10, completionTokens: 5 },
      });
    });

    expect(screen.getByText("Immediate final")).toBeInTheDocument();
    expect(screen.getByText(/10/)).toBeInTheDocument();
  });
});
