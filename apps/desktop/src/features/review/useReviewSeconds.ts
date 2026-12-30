import { useCallback, useEffect, useRef } from "react";

/** Mount once per card, exercise, or sprint. Hidden windows do not count as study time. */
export function useReviewSeconds() {
  const timer = useRef({ elapsed: 0, started: null as number | null });
  useEffect(() => {
    const updateVisibility = () => {
      const clock = timer.current;
      const now = performance.now();
      if (clock.started !== null) clock.elapsed += now - clock.started;
      clock.started = document.hidden ? null : now;
    };
    timer.current = { elapsed: 0, started: null };
    updateVisibility();
    document.addEventListener("visibilitychange", updateVisibility);
    return () => document.removeEventListener("visibilitychange", updateVisibility);
  }, []);
  return useCallback(() => {
    const { elapsed, started } = timer.current;
    const ms = elapsed + (started === null ? 0 : performance.now() - started);
    return Math.floor(ms / 1000) || undefined;
  }, []);
}
