import { useLocation, useNavigate } from "react-router";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { useStore } from "zustand";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { api, type ArtifactDetail, type ArtifactSummary } from "@/lib/ipc";
import { decodeReviewMeta, type ReviewMeta } from "@/lib/reviewIpc";

export function reviewMetadata(activeId: string | null | undefined, detail?: ArtifactDetail) {
  if (!activeId || detail?.summary.id !== activeId) return null;
  try {
    return decodeReviewMeta(JSON.parse(detail.metadataJson).reviewV1);
  } catch {
    return null;
  }
}
export interface ReviewContext {
  artifactId: string;
  meta: ReviewMeta;
  navigatePage: (id: string, page: number, button?: HTMLButtonElement) => void;
  restoreScroll?: () => void;
}

function publicationQuery(item: ArtifactSummary) {
  return {
    queryKey: ["artifact", item.id],
    queryFn: async () => {
      const detail = await api.artifactGet(item.id);
      if (detail?.summary.id !== item.id || detail.summary.courseId !== item.courseId)
        throw { code: "review_source_stale", message: "" };
      return detail;
    },
    retry: false,
    staleTime: Infinity,
  };
}

// Only the selected publication may load content. Titles and task IDs help
// disambiguate the list but do not establish which publication is the base.
export function useReviewPublication(items: ArtifactSummary[], initial?: string, enabled = true) {
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const { generation, restoring } = useStore(workspace);
  const [selected, setSelected] = useState({ generation, id: initial });
  const active =
    (selected.generation === generation && items.find((item) => item.id === selected.id)) ||
    items[0];
  const query = useQuery({
    ...(active
      ? publicationQuery(active)
      : { queryKey: ["artifact", null], queryFn: async () => null }),
    enabled: enabled && !restoring && !!active,
  });
  const detail =
    !restoring &&
    active &&
    query.data?.summary.id === active.id &&
    query.data.summary.courseId === active.courseId
      ? query.data
      : undefined;
  const change = useMutation({
    mutationKey: ["reviewPublication", generation],
    mutationFn: (item: ArtifactSummary) => qc.fetchQuery(publicationQuery(item)),
  });
  function select(item: ArtifactSummary) {
    if (restoring || !enabled) return;
    change.mutate(item, {
      onSuccess: (result) => {
        const current = workspace.getState();
        if (
          !current.restoring &&
          current.generation === generation &&
          result.summary.id === item.id &&
          result.summary.courseId === item.courseId
        )
          setSelected({ generation, id: item.id });
      },
    });
  }
  const labels = useMemo(() => {
    const titles = new Map<string, number>();
    const tasks = new Map<string, number>();
    for (const { title, taskId } of items) {
      titles.set(title, (titles.get(title) ?? 0) + 1);
      if (taskId) tasks.set(taskId, (tasks.get(taskId) ?? 0) + 1);
    }
    return items.map(({ title, taskId, id }) =>
      titles.get(title)! > 1 || (taskId && tasks.get(taskId)! > 1) ? title + " · " + id : title,
    );
  }, [items]);
  return {
    activeId: active?.id ?? "",
    detail,
    select,
    labels,
    loading: query.isLoading,
    pending: change.isPending,
    error: change.error ?? query.error,
    reset: () => {
      change.reset();
      setSelected({ generation, id: undefined });
    },
  };
}

type Bookmark = {
  location: string;
  generation: number;
  courseId?: string | null;
  artifactId: string;
  scroll: number;
  anchor?: SourceAnchor;
};

type SourceAnchor = { key: string; index: number; offset: number };

function sourceAnchor(main: HTMLElement, button: HTMLButtonElement): SourceAnchor | undefined {
  const key = button.dataset.reviewJump;
  if (!key || !main.contains(button)) return;
  const index = [...main.querySelectorAll("[data-review-jump]")].indexOf(button);
  const bounds = button.getBoundingClientRect();
  if (!bounds.height) return;
  const offset = bounds.top - main.getBoundingClientRect().top;
  return { key, index, offset };
}

function restorePosition(main: HTMLElement, bookmark: Bookmark) {
  const anchor = bookmark.anchor;
  const target = anchor && main.querySelectorAll<HTMLElement>("[data-review-jump]")[anchor.index];
  if (!target || target.dataset.reviewJump !== anchor.key) {
    main.scrollTop = bookmark.scroll;
    return;
  }
  // Content visibility, scroll anchoring and math rendering can each
  // update layout on a different frame. Yield immediately to user input.
  const pending = new AbortController();
  const cancel = () => pending.abort();
  for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) {
    window.addEventListener(event, cancel, { capture: true, passive: true, signal: pending.signal });
  }
  let frames = 6;
  const align = () => {
    if (pending.signal.aborted || !target.isConnected) return cancel();
    const delta = target.getBoundingClientRect().top - main.getBoundingClientRect().top - anchor.offset;
    if (Math.abs(delta) >= 1) main.scrollTop += delta;
    if (frames-- > 0) requestAnimationFrame(align);
    else cancel();
  };
  align();
}

const bookmarks = new WeakMap<QueryClient, Bookmark>();

export function useReviewReading() {
  const location = useLocation().key;
  const navigate = useNavigate();
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const { generation, restoring } = useStore(workspace);
  const previous = bookmarks.get(qc);
  const bookmark =
    previous?.location === location && previous.generation === generation ? previous : undefined;
  function context(
    activeId: string | null | undefined,
    detail?: ArtifactDetail,
  ): ReviewContext | undefined {
    const meta = reviewMetadata(activeId, detail);
    if (!meta || !activeId || restoring) return;
    return {
      artifactId: activeId,
      meta,
      navigatePage: (id, page, button) => {
        const current = workspace.getState();
        if (page < 1 || current.restoring || current.generation !== generation) return;
        const main = document.querySelector("main");
        bookmarks.set(qc, {
          location,
          generation,
          courseId: detail?.summary.courseId,
          artifactId: activeId,
          scroll: main?.scrollTop ?? 0,
          anchor: main && button ? sourceAnchor(main, button) : undefined,
        });
        void navigate("/reader/" + encodeURIComponent(id) + "?page=" + page);
      },
      restoreScroll: () => {
        if (bookmark?.artifactId !== activeId || bookmarks.get(qc) !== bookmark) return;
        const main = document.querySelector("main");
        if (main) restorePosition(main, bookmark);
        bookmarks.delete(qc);
      },
    };
  }
  return { bookmark, context };
}
