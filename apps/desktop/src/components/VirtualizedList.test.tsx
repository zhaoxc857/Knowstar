import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { findStartIndex, VirtualizedList } from "./VirtualizedList";

interface DemoItem {
  id: string;
  label: string;
}

function makeItems(count: number): DemoItem[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `item-${i}`,
    label: `Row #${i}`,
  }));
}

describe("VirtualizedList", () => {
  const originalResizeObserver = globalThis.ResizeObserver;

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    globalThis.ResizeObserver = originalResizeObserver;
  });

  it("binary-searches prefix offsets accurately in findStartIndex", () => {
    // 4 items of 100px each -> offsets [0, 100, 200, 300, 400]
    const offsets = [0, 100, 200, 300, 400];
    expect(findStartIndex(offsets, 4, 0)).toBe(0);
    expect(findStartIndex(offsets, 4, 99)).toBe(0);
    expect(findStartIndex(offsets, 4, 100)).toBe(1);
    expect(findStartIndex(offsets, 4, 250)).toBe(2);
    expect(findStartIndex(offsets, 4, 999)).toBe(3);
    expect(findStartIndex([0], 0, 100)).toBe(0);
  });

  it("renders small lists directly without virtualization overhead", () => {
    const items = makeItems(12);
    render(
      <VirtualizedList
        items={items}
        getItemKey={(it) => it.id}
        estimatedItemHeight={80}
        virtualizeThreshold={30}
        testId="vlist-small"
        fallbackClassName="space-y-2"
        renderItem={(it) => <div data-testid={it.id}>{it.label}</div>}
      />,
    );

    const container = screen.getByTestId("vlist-small");
    expect(container).toHaveAttribute("data-virtualized", "false");
    expect(container).toHaveAttribute("data-total-count", "12");
    expect(container).toHaveAttribute("data-rendered-count", "12");
    expect(container.className).toContain("space-y-2");
    expect(screen.getByTestId("item-0")).toBeInTheDocument();
    expect(screen.getByTestId("item-11")).toBeInTheDocument();
  });

  it("gracefully falls back to full render in jsdom when viewport height is unmeasured (0)", () => {
    const items = makeItems(60);
    render(
      <VirtualizedList
        items={items}
        getItemKey={(it) => it.id}
        estimatedItemHeight={100}
        virtualizeThreshold={30}
        testId="vlist-jsdom-fallback"
        renderItem={(it) => <div data-testid={it.id}>{it.label}</div>}
      />,
    );

    const container = screen.getByTestId("vlist-jsdom-fallback");
    expect(container).toHaveAttribute("data-virtualized", "false");
    expect(container).toHaveAttribute("data-total-count", "60");
    expect(container).toHaveAttribute("data-rendered-count", "60");
    expect(screen.getByTestId("item-0")).toBeInTheDocument();
    expect(screen.getByTestId("item-59")).toBeInTheDocument();
  });

  it("virtualizes large lists when viewport height is measured, updates window on scroll, and responds to ResizeObserver", () => {
    type ObserverCb = (entries: ResizeObserverEntry[]) => void;
    const observers: Array<{ cb: ObserverCb; targets: Set<Element> }> = [];

    class MockResizeObserver {
      private record: { cb: ObserverCb; targets: Set<Element> };
      constructor(cb: ObserverCb) {
        this.record = { cb, targets: new Set() };
        observers.push(this.record);
      }
      observe(target: Element) {
        this.record.targets.add(target);
      }
      unobserve(target: Element) {
        this.record.targets.delete(target);
      }
      disconnect() {
        this.record.targets.clear();
      }
    }
    globalThis.ResizeObserver = MockResizeObserver as unknown as typeof ResizeObserver;

    const items = makeItems(200);
    const { rerender } = render(
      <VirtualizedList
        items={items}
        getItemKey={(it) => it.id}
        estimatedItemHeight={100}
        gap={10}
        overscan={2}
        virtualizeThreshold={30}
        maxHeight={400}
        testId="vlist-large"
        renderItem={(it) => <div data-testid={it.id}>{it.label}</div>}
      />,
    );

    const container = screen.getByTestId("vlist-large");
    // Simulate real browser ResizeObserver reporting 400px viewport height
    const containerObserver = observers.find((o) => o.targets.has(container));
    expect(containerObserver).toBeDefined();

    act(() => {
      containerObserver!.cb([
        {
          target: container,
          contentRect: { height: 400 } as DOMRectReadOnly,
        } as unknown as ResizeObserverEntry,
      ]);
    });

    expect(container).toHaveAttribute("data-virtualized", "true");
    expect(container).toHaveAttribute("data-total-count", "200");
    const initialRendered = Number(container.getAttribute("data-rendered-count"));
    expect(initialRendered).toBeGreaterThan(0);
    expect(initialRendered).toBeLessThan(20);
    expect(screen.getByTestId("item-0")).toBeInTheDocument();
    expect(screen.queryByTestId("item-150")).not.toBeInTheDocument();

    // Scroll deep into the list (~item 100: 100 * 110px = 11000px)
    fireEvent.scroll(container, { target: { scrollTop: 11000 } });
    expect(screen.queryByTestId("item-0")).not.toBeInTheDocument();
    expect(screen.getByTestId("item-100")).toBeInTheDocument();
    expect(screen.getByTestId("item-103")).toBeInTheDocument();

    // Dynamic row height resize via ResizeObserver updates spacer total height
    const row100Wrapper = screen.getByTestId("item-100").parentElement as HTMLElement;
    const rowObserver = observers.find((o) => o.targets.has(row100Wrapper));
    expect(rowObserver).toBeDefined();
    act(() => {
      rowObserver!.cb([
        {
          target: row100Wrapper,
          borderBoxSize: [{ blockSize: 240, inlineSize: 600 }],
          contentRect: { height: 240 } as DOMRectReadOnly,
        } as unknown as ResizeObserverEntry,
      ]);
    });
    const spacer = container.firstElementChild as HTMLElement;
    // 199 items * 100 + 1 item * 240 + 199 gaps * 10 = 19900 + 240 + 1990 = 22130px
    expect(spacer.style.height).toBe("22130px");

    // Shrinking list while scrolled far down safely clamps and renders remaining tail items
    rerender(
      <VirtualizedList
        items={makeItems(40)}
        getItemKey={(it) => it.id}
        estimatedItemHeight={100}
        gap={10}
        overscan={2}
        virtualizeThreshold={30}
        maxHeight={400}
        testId="vlist-large"
        renderItem={(it) => <div data-testid={it.id}>{it.label}</div>}
      />,
    );
    expect(screen.getByTestId("item-39")).toBeInTheDocument();
  });

  it("supports fixedHeight mode without per-item ResizeObserver overhead", () => {
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(300);

    const items = makeItems(80);
    render(
      <VirtualizedList
        items={items}
        getItemKey={(it) => it.id}
        estimatedItemHeight={60}
        fixedHeight
        gap={0}
        overscan={1}
        virtualizeThreshold={30}
        maxHeight={300}
        testId="vlist-fixed"
        renderItem={(it) => <div data-testid={it.id}>{it.label}</div>}
      />,
    );

    const container = screen.getByTestId("vlist-fixed");
    expect(container).toHaveAttribute("data-virtualized", "true");
    const spacer = container.firstElementChild as HTMLElement;
    expect(spacer.style.height).toBe("4800px");
    expect(screen.getByTestId("item-0")).toBeInTheDocument();
    expect(screen.queryByTestId("item-50")).not.toBeInTheDocument();
  });
});
