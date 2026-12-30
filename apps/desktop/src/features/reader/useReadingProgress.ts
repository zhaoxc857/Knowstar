import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Material } from "@/lib/ipc";
import { readReading, saveReading } from "@/lib/studyResume";

interface PositionInput {
  workspace: string | null;
  material?: Material;
  totalPages: number | null;
  currentPage: number;
  sectionId: string | null;
  explicitPage: number | null;
  citation: boolean;
  readable: boolean;
}

/** Only publish a location once the reader has applied the requested page.
 * In particular, the first paint at page one is not a new reading position. */
export function useReadingProgress({
  workspace, material, currentPage, totalPages, sectionId, explicitPage, citation, readable,
}: PositionInput) {
  const id = material?.id;
  const hash = material?.sha256;
  const implicit = explicitPage === null && !citation;
  const resume = useMemo(() => {
    if (!implicit || !workspace || !id || !hash) return null;
    const stored = readReading(workspace, id);
    return stored?.sourceHash === hash ? stored : null;
  }, [implicit, workspace, id, hash]);
  const targetPage = Math.min(totalPages ?? Infinity, explicitPage ?? resume?.page ?? 1);
  const [failed, setFailed] = useState(false);
  const trackScroll = useRef<((ratio: number) => void) | null>(null);
  const title = material?.title;
  const courseId = material?.courseId;
  const kind = material?.kind;
  useLayoutEffect(() => {
    if (!readable || !workspace || !id || !hash || !totalPages || !kind || title == null || courseId == null ||
        currentPage !== targetPage || (citation && explicitPage === null)) return;
    const position = {
      materialId: id, sourceHash: hash, title, courseId, kind,
      page: currentPage, totalPages, sectionId: sectionId ?? resume?.sectionId,
    };
    const write = (scrollRatio?: number) => saveReading(workspace, { ...position, scrollRatio });
    setFailed(!write(resume?.scrollRatio));
    let timer: number | undefined;
    let latest: number | undefined;
    const flush = () => {
      window.clearTimeout(timer);
      timer = undefined;
      if (latest !== undefined) setFailed(!write(latest));
      latest = undefined;
    };
    trackScroll.current = ratio => {
      latest = ratio;
      timer ??= window.setTimeout(flush, 250);
    };
    window.addEventListener("pagehide", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      trackScroll.current = null;
      flush();
    };
  }, [citation, courseId, currentPage, explicitPage, hash, id, kind, readable, resume, sectionId, targetPage, title, totalPages, workspace]);

  return { resume, failed, onTextScroll: (ratio: number) => trackScroll.current?.(ratio) };
}
