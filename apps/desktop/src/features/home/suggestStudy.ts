import type { TFunction } from "i18next";
import type { PlanDailyTaskView, StudyFocus } from "@/lib/ipc";
import { buildPlanTaskDeepLink, formatLocalDateYmd } from "@/lib/learningNavigation";

// Compare local calendar dates, including on daylight-saving transitions.
function examReason(focus: StudyFocus, t: TFunction, now: Date) {
  if (!focus.examDay || !focus.planId) return null;
  const today = formatLocalDateYmd(now);
  const days = (Date.parse(focus.examDay) - Date.parse(today)) / 86_400_000;
  if (!Number.isInteger(days) || days < 0) return null;
  if (days === 0) {
    if (focus.examMinute != null && focus.examMinute <= now.getHours() * 60 + now.getMinutes()) return null;
    return t("home.focus.today");
  }
  return days === 1 ? t("home.focus.tomorrow") : t("home.focus.exam", { days });
}

export function suggestStudy(focus: StudyFocus, tasks: PlanDailyTaskView[], t: TFunction, now = new Date()) {
  const { courseId, materialId, kpId, mistakeId, recentCorrect, recentTotal, practiceTier, planId } = focus;
  const exam = examReason(focus, t, now);
  if (!mistakeId && !kpId) {
    if (!exam || !planId) return null;
    const next = tasks.find(task => !task.completed && task.planId === planId &&
      (!task.courseId || task.courseId === courseId));
    return {
      label: t(next ? "home.focus.task" : "home.focus.plan"),
      title: [focus.subject, next?.title].filter(Boolean).join(" · "),
      progress: exam,
      to: next ? buildPlanTaskDeepLink(planId, next.stage, next.kpId) : "/plans/" + encodeURIComponent(planId),
    };
  }
  const params = new URLSearchParams({ tab: mistakeId ? "mistakes" : "practice" });
  if (materialId) params.set("materialId", materialId);
  if (mistakeId) params.set("mistakeId", mistakeId);
  else if (kpId) params.set("kpId", kpId);
  const action = !mistakeId ? "practice" : focus.mistakeStatus === "reviewed" ? "verify" : "correct";
  const reasons = [
    exam,
    practiceTier === "weak" && t("home.focus.weak"),
    recentTotal > 0 && t("home.focus.accuracy", { total: recentTotal, correct: recentCorrect }),
    !recentTotal && mistakeId && t(focus.mistakeStatus === "reviewed" ? "home.focus.reviewed" : "home.focus.open"),
  ];
  return {
    label: t(`home.focus.${action}`),
    title: [focus.subject, focus.kpTitle].filter(Boolean).join(" · "),
    progress: reasons.filter(Boolean).join(" · "),
    to: (materialId ? "/files" : "/courses/" + encodeURIComponent(courseId)) + "?" + params,
  };
}
