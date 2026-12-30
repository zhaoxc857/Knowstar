import type { TFunction } from "i18next";
import type { StudyCourse, StudyDay } from "@/lib/profileIpc";

export function duration(t: TFunction, ms: number) {
  const minutes = Math.floor(ms / 60_000);
  if (minutes === 0 && ms > 0) return t("profile.small");
  const hours = Math.floor(minutes / 60);
  return [
    hours ? t("profile.hours", { n: hours }) : "",
    minutes % 60 || !hours ? t("profile.minutes", { n: minutes % 60 }) : "",
  ].filter(Boolean).join(" ");
}

export function dayInfo(t: TFunction, day?: StudyDay) {
  if (!day || day.coverage === "unrecorded") return t("profile.unrecorded");
  if (day.coverage === "future") return t("profile.future");
  const partial = day.coverage === "partial";
  return [
    partial && day.effectiveMs === 0 ? t("profile.unknownTime") : duration(t, day.effectiveMs),
    t("profile.nEvents", { n: day.activityCount }),
    partial && t("profile.partial"),
    day.autoMs > 0 && t("profile.autoMarker"),
    day.hasManual && t("profile.manualMarker"),
  ].filter(Boolean).join(" · ");
}

export function courseLabel(t: TFunction, course?: StudyCourse) {
  if (!course?.courseId) return t("profile.uncategorized");
  return course.deleted ? t("profile.deleted", { title: course.title }) : course.title;
}

export function clock(timeZone: string, ms: number, seconds = false) {
  return new Intl.DateTimeFormat("en-GB", {
    timeZone, hourCycle: "h23", hour: "2-digit", minute: "2-digit", second: seconds ? "2-digit" : undefined,
  }).format(ms);
}

export function studyError(t: TFunction, error: unknown) {
  const code = error && typeof error === "object" && "code" in error ? error.code : null;
  return typeof code === "string" && /^(study|profile)_[a-z_]+$/.test(code)
    ? t(["profile." + code, "profile.fail"]) : t("profile.fail");
}
