import { useCallback, useRef, useState } from "react";
import { ArrowDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

export function useConversationScroll() {
  const { t } = useTranslation();
  const viewport = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const [paused, setPaused] = useState(false);

  const syncScroll = useCallback(() => {
    const el = viewport.current;
    if (el && following.current) {
      // Keep outer readers and the quick note rail in place.
      el.scrollTop = Math.max(0, el.scrollHeight - el.clientHeight);
    }
  }, []);

  const jumpToLatest = useCallback(() => {
    following.current = true;
    setPaused(false);
    syncScroll();
  }, [syncScroll]);

  function handleScroll() {
    const el = viewport.current;
    if (!el) return;
    const nearEnd = el.scrollHeight - el.scrollTop - el.clientHeight <= 24;
    if (nearEnd === following.current) return;
    following.current = nearEnd;
    setPaused(!nearEnd);
  }

  const label = t("tutor.actions.latest");
  const jumpButton = paused && (
    <Button type="button" size="icon" variant="outline" title={label} aria-label={label}
      onClick={jumpToLatest}
      className="absolute bottom-full left-1/2 z-10 mb-2 size-8 -translate-x-1/2 rounded-full bg-background shadow-sm">
      <ArrowDown aria-hidden className="size-4" />
    </Button>
  );
  return { viewport, syncScroll, jumpToLatest, handleScroll, jumpButton };
}
