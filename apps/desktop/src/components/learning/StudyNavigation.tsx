import { ArrowLeft } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useLocation, useNavigate, type Location } from "react-router";
import { Button } from "@/components/ui/button";
import type { ResolvedChunk } from "@/lib/ipc";

export type StudyOrigin =
  | { kind: "reader"; page: number }
  | { kind: "note"; refId?: string }
  | { kind: "point"; kpId: string }
  | { kind: "question"; questionId: string; questionIds: string[] };

type Step = { href: string; origin: StudyOrigin };
const workspace = /^\/(?:files|(?:plans|courses)\/[^/?#\\]+)$/;

export function studyPath(courseId: string, implicit: boolean) {
  return implicit ? "/files" : "/courses/" + encodeURIComponent(courseId);
}

export function studyTarget(path: string, tab: "practice" | "knowledgePoints", materialId?: string | null,
  focus?: { questionId: string } | { kpId: string }) {
  const params = new URLSearchParams({ tab, ...(materialId ? { materialId } : {}), ...focus });
  return path + "?" + params;
}

export function chunkTarget(chunk: ResolvedChunk) {
  return "/reader/" + encodeURIComponent(chunk.materialId) + "?page=" + Math.max(1, chunk.pageStart)
    + "&chunkId=" + encodeURIComponent(chunk.chunkId);
}

function trail(location: Location): Step[] {
  const steps = location.state?.studyTrail;
  if (!Array.isArray(steps)) return [];
  return steps.filter(step => {
    if (!step?.origin || typeof step.href !== "string") return false;
    const path = step.href.split("?")[0];
    return workspace.test(path) || path === "/notes" || /^\/reader\/[^/?#\\]+$/.test(path);
  });
}

// Only identifiers travel in router state. The destination revalidates them
// against the live course / plan / file before showing the selected item.
export function studyState(location: Location, origin: StudyOrigin) {
  const { pathname, search } = location;
  const params = new URLSearchParams(search);
  if (origin.kind === "reader") params.set("page", String(origin.page));
  if (origin.kind === "note" && origin.refId) params.set("ref", origin.refId);
  if (origin.kind === "point") {
    params.set("tab", "knowledgePoints");
    params.set("kpId", origin.kpId);
  }
  if (origin.kind === "question") {
    params.set("tab", "practice");
    params.set("questionId", origin.questionId);
    // The original set may have been opened from a now-outdated resume
    // position or a filter that the student has since changed.
    for (const key of ["resume", "retestBatchId", "source", "kpId"]) params.delete(key);
  }
  return {
    studyTrail: [...trail(location).slice(-5), { href: pathname + "?" + params, origin }],
    studyPrevious: pathname + search,
  };
}

export function useStudyBack() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const location = useLocation();
  const steps = trail(location);
  const step = steps.pop();
  if (!step) return null;
  const { origin, href } = step;
  const label = origin.kind === "reader" ? t("studyLinks.reader", { page: origin.page })
    : t(`studyLinks.${origin.kind}`);
  const studyQuestionIds = origin.kind === "question" ? origin.questionIds : undefined;
  return { label, go: () => {
    if (!studyQuestionIds && href === location.state?.studyPrevious) void navigate(-1);
    else void navigate(href, { replace: true, state: { studyTrail: steps, studyQuestionIds } });
  } };
}

export function StudyBackButton() {
  const back = useStudyBack();
  return back && <Button type="button" variant="outline" size="sm" onClick={back.go}>
    <ArrowLeft />{back.label}
  </Button>;
}
