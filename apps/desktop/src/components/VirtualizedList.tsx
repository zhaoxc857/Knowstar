import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type UIEvent,
} from "react";
import { cn } from "@/lib/utils";

const useIsomorphicLayoutEffect =
  typeof window !== "undefined" ? useLayoutEffect : useEffect;

export interface VirtualizedListProps<T> {
  items: readonly T[];
  getItemKey: (item: T, index: number) => string | number;
  renderItem: (item: T, index: number) => ReactNode;
  /** Estimated height (in px) for each item before DOM measurement. */
  estimatedItemHeight: number;
  /** When true, skips per-item ResizeObserver measurement and uses `estimatedItemHeight`. */
  fixedHeight?: boolean;
  /** Vertical gap (in px) between consecutive items. Defaults to 12. */
  gap?: number;
  /** Extra items rendered above and below the visible viewport. Defaults to 5. */
  overscan?: number;
  /** Minimum number of items before virtual scrolling activates. Defaults to 30. */
  virtualizeThreshold?: number;
  /** Maximum scroll container height when virtualized (CSS length or px number). Defaults to "70vh". */
  maxHeight?: string | number;
  /** Class applied to the scroll container when virtualization is active or pending measurement. */
  className?: string;
  /** Class applied to the non-virtualized stack wrapper (small lists / jsdom fallback). */
  fallbackClassName?: string;
  /** Optional `data-testid` applied to the outer container. */
  testId?: string;
  /** Optional `aria-label` applied to the outer container. */
  ariaLabel?: string;
}

/**
 * Binary searches prefix-sum offsets to find the first item whose bottom edge
 * extends past `scrollTop`.
 */
export function findStartIndex(
  offsets: readonly number[],
  itemCount: number,
  scrollTop: number,
): number {
  if (itemCount <= 0 || scrollTop <= 0) return 0;
  let low = 0;
  let high = itemCount - 1;
  while (low < high) {
    const mid = (low + high) >>> 1;
    // offsets[mid + 1] is the bottom edge (including gap) of item `mid`
    if (offsets[mid + 1] <= scrollTop) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

function measureElementHeight(el: HTMLElement): number {
  const rectHeight = el.getBoundingClientRect().height;
  if (Number.isFinite(rectHeight) && rectHeight > 0) {
    return rectHeight;
  }
  if (el.offsetHeight > 0) {
    return el.offsetHeight;
  }
  return 0;
}

interface VirtualRowProps {
  itemKey: string | number;
  index: number;
  top: number;
  registerRowRef: (key: string | number, node: HTMLDivElement | null) => void;
  children: ReactNode;
}

function VirtualRow({
  itemKey,
  index,
  top,
  registerRowRef,
  children,
}: VirtualRowProps) {
  const refCallback = useCallback(
    (node: HTMLDivElement | null) => {
      registerRowRef(itemKey, node);
    },
    [itemKey, registerRowRef],
  );

  return (
    <div
      data-virtual-index={index}
      ref={refCallback}
      style={{
        position: "absolute",
        top: `${top}px`,
        left: 0,
        right: 0,
      }}
    >
      {children}
    </div>
  );
}

export function VirtualizedList<T>({
  items,
  getItemKey,
  renderItem,
  estimatedItemHeight,
  fixedHeight = false,
  gap = 12,
  overscan = 5,
  virtualizeThreshold = 30,
  maxHeight = "70vh",
  className,
  fallbackClassName,
  testId,
  ariaLabel,
}: VirtualizedListProps<T>) {
  const safeEstimatedHeight = Math.max(16, estimatedItemHeight);
  const safeGap = Math.max(0, gap);
  const safeOverscan = Math.max(0, overscan);
  const shouldConsiderVirtualizing = items.length > virtualizeThreshold;

  const containerRef = useRef<HTMLDivElement | null>(null);
  const [viewportHeight, setViewportHeight] = useState<number | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [measuredHeights, setMeasuredHeights] = useState<ReadonlyMap<string | number, number>>(
    () => new Map(),
  );

  // Measure scroll container viewport height + react to resizes.
  useIsomorphicLayoutEffect(() => {
    if (!shouldConsiderVirtualizing) {
      setViewportHeight(null);
      setScrollTop(0);
      return;
    }
    const el = containerRef.current;
    if (!el) return;

    const readHeight = () => {
      const next = Math.round(el.clientHeight || el.getBoundingClientRect().height || 0);
      setViewportHeight((prev) => (prev === next ? prev : next));
    };

    readHeight();

    if (typeof ResizeObserver === "undefined") {
      return;
    }

    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      const boxHeight = entry?.contentRect?.height ?? el.clientHeight ?? 0;
      const next = Math.round(boxHeight);
      setViewportHeight((prev) => (prev === next ? prev : next));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [shouldConsiderVirtualizing]);

  // Shared ResizeObserver for dynamic-height virtual rows.
  const rowElementsRef = useRef<Map<HTMLElement, string | number>>(new Map());
  const rowObserverRef = useRef<ResizeObserver | null>(null);

  useEffect(() => {
    if (!shouldConsiderVirtualizing || fixedHeight || typeof ResizeObserver === "undefined") {
      rowObserverRef.current?.disconnect();
      rowObserverRef.current = null;
      return;
    }

    const observer = new ResizeObserver((entries) => {
      const updates: Array<[string | number, number]> = [];
      for (const entry of entries) {
        const target = entry.target as HTMLElement;
        const key = rowElementsRef.current.get(target);
        if (key === undefined) continue;
        const h =
          entry.borderBoxSize?.[0]?.blockSize ??
          entry.contentRect?.height ??
          measureElementHeight(target);
        if (h > 0) {
          updates.push([key, Math.round(h)]);
        }
      }
      if (updates.length === 0) return;
      setMeasuredHeights((prev) => {
        let changed = false;
        let next: Map<string | number, number> | null = null;
        for (const [k, h] of updates) {
          const existing = prev.get(k);
          if (existing === undefined || Math.abs(existing - h) > 1) {
            if (!next) next = new Map(prev);
            next.set(k, h);
            changed = true;
          }
        }
        return changed && next ? next : prev;
      });
    });

    rowObserverRef.current = observer;
    for (const el of rowElementsRef.current.keys()) {
      observer.observe(el);
    }

    return () => {
      observer.disconnect();
      if (rowObserverRef.current === observer) {
        rowObserverRef.current = null;
      }
    };
  }, [fixedHeight, shouldConsiderVirtualizing]);

  const registerRowRef = useCallback(
    (key: string | number, node: HTMLDivElement | null) => {
      const map = rowElementsRef.current;
      const observer = rowObserverRef.current;

      // Remove any prior element mapped to this key
      for (const [el, existingKey] of map.entries()) {
        if (existingKey === key && el !== node) {
          observer?.unobserve(el);
          map.delete(el);
        }
      }

      if (!node || fixedHeight) return;

      map.set(node, key);
      observer?.observe(node);

      const h = Math.round(measureElementHeight(node));
      if (h > 0) {
        setMeasuredHeights((prev) => {
          const existing = prev.get(key);
          if (existing !== undefined && Math.abs(existing - h) <= 1) {
            return prev;
          }
          const next = new Map(prev);
          next.set(key, h);
          return next;
        });
      }
    },
    [fixedHeight],
  );

  // Prefix-sum offset table for O(log N) scroll window calculation.
  const { offsets, totalHeight } = useMemo(() => {
    const n = items.length;
    const arr = new Array<number>(n + 1);
    arr[0] = 0;
    for (let i = 0; i < n; i++) {
      const key = getItemKey(items[i], i);
      const itemHeight = fixedHeight
        ? safeEstimatedHeight
        : (measuredHeights.get(key) ?? safeEstimatedHeight);
      const step = i < n - 1 ? itemHeight + safeGap : itemHeight;
      arr[i + 1] = arr[i] + step;
    }
    return { offsets: arr, totalHeight: arr[n] };
  }, [fixedHeight, getItemKey, items, measuredHeights, safeEstimatedHeight, safeGap]);

  const handleScroll = useCallback((event: UIEvent<HTMLDivElement>) => {
    setScrollTop(event.currentTarget.scrollTop);
  }, []);

  // Case 1: Small list (<= threshold) -> plain full render with zero scroll container overhead.
  if (!shouldConsiderVirtualizing) {
    return (
      <div
        data-testid={testId}
        data-virtualized="false"
        data-total-count={items.length}
        data-rendered-count={items.length}
        aria-label={ariaLabel}
        className={cn(fallbackClassName ?? className)}
      >
        {items.map((item, index) => (
          <div key={getItemKey(item, index)}>{renderItem(item, index)}</div>
        ))}
      </div>
    );
  }

  // Case 2: Large list in unmeasured / jsdom environment (viewportHeight === 0) -> graceful full render.
  if (viewportHeight === 0) {
    return (
      <div
        ref={containerRef}
        data-testid={testId}
        data-virtualized="false"
        data-total-count={items.length}
        data-rendered-count={items.length}
        aria-label={ariaLabel}
        className={cn(fallbackClassName ?? className)}
      >
        {items.map((item, index) => (
          <div key={getItemKey(item, index)}>{renderItem(item, index)}</div>
        ))}
      </div>
    );
  }

  // Case 3: Active virtualization (or pre-layout initial window before first useLayoutEffect).
  const isMeasured = viewportHeight !== null && viewportHeight > 0;
  const effectiveViewport = isMeasured ? viewportHeight : safeEstimatedHeight * 8;
  const maxScrollTop = Math.max(0, totalHeight - effectiveViewport);
  const clampedScrollTop = Math.min(Math.max(0, scrollTop), maxScrollTop);

  const firstVisible = findStartIndex(offsets, items.length, clampedScrollTop);
  let lastVisible = firstVisible;
  const viewportBottom = clampedScrollTop + effectiveViewport;
  while (lastVisible < items.length - 1 && offsets[lastVisible] < viewportBottom) {
    lastVisible += 1;
  }

  const startIndex = Math.max(0, firstVisible - safeOverscan);
  const endIndex = Math.min(items.length - 1, lastVisible + safeOverscan);
  const visibleSlice = items.slice(startIndex, endIndex + 1);

  return (
    <div
      ref={containerRef}
      data-testid={testId}
      data-virtualized={isMeasured ? "true" : "pending"}
      data-total-count={items.length}
      data-rendered-count={visibleSlice.length}
      aria-label={ariaLabel}
      onScroll={handleScroll}
      style={{
        maxHeight: typeof maxHeight === "number" ? `${maxHeight}px` : maxHeight,
      }}
      className={cn("overflow-y-auto pr-1", className)}
    >
      <div style={{ height: `${totalHeight}px`, position: "relative", width: "100%" }}>
        {visibleSlice.map((item, offsetIdx) => {
          const index = startIndex + offsetIdx;
          const key = getItemKey(item, index);
          const top = offsets[index];
          return (
            <VirtualRow
              key={key}
              itemKey={key}
              index={index}
              top={top}
              registerRowRef={registerRowRef}
            >
              {renderItem(item, index)}
            </VirtualRow>
          );
        })}
      </div>
    </div>
  );
}
