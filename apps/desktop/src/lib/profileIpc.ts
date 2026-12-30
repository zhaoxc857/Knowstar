import { invokeCommand as invoke } from "./invoke";

export interface LocalProfile {
  workspaceId: string;
  nickname: string;
  signature: string;
  avatar: string | null;
  revision: number;
  createdAt: number;
  updatedAt: number;
}

export interface ProfileInput {
  nickname: string;
  signature: string;
  avatar: string | null;
  expectedRevision: number;
  generation: number;
}

export interface StudySettings {
  enabled: boolean;
  timezone: string;
  startedAt: number;
  idleSeconds: number;
  generation: number;
}

export interface StudyFilter {
  from: string | null;
  to: string | null;
  courseId: string | null;
}

export interface StudyDay {
  day: string;
  effectiveMs: number;
  autoMs: number;
  manualExclusiveMs: number;
  manualRawMs: number;
  activityCount: number;
  hasManual: boolean;
  coverage: string;
  timeLevel: number;
  activityLevel: number;
}

export interface StudyCourse {
  courseId: string | null;
  title: string;
  deleted: boolean;
  effectiveMs: number;
  activityCount: number;
  completedTasks: number;
  totalTasks: number;
  mastery: number | null;
}

export interface StudySummary {
  timezone: string;
  today: string;
  days: StudyDay[];
  courses: StudyCourse[];
  effectiveMs: number;
  activityCount: number;
  learningDays: number;
  streak: number;
  streakEnd: string;
  notes: number;
  attempts: number;
  reviews: number;
  focuses: number;
  artifacts: number;
  metricVersion: number;
}

export interface StudyRecord {
  id: string;
  recordType: string;
  revision: number;
  kind: string;
  source: string;
  courseId: string | null;
  courseTitle: string | null;
  materialId: string | null;
  entityType: string | null;
  entityId: string | null;
  available: boolean;
  startMs: number;
  endMs: number;
  effectiveMs: number;
  note: string | null;
}

export interface ManualInput {
  day: string;
  start: string;
  end: string;
  courseId: string | null;
  kind: string;
  note: string | null;
  id: string | null;
  expectedRevision: number | null;
  clientRequestId: string;
  timezone: string;
}

export interface StudyConflict {
  courseId: string | null;
  courseTitle: string | null;
  startMs: number;
  endMs: number;
}

export interface ManualPreview {
  rawMs: number;
  addedMs: number;
  conflicts: StudyConflict[];
}

export interface DeleteInput {
  id: string;
  recordType: string;
  expectedRevision: number;
}

export interface StudyPulse {
  action: string;
  sessionId: string;
  generation: number;
  kind: string;
  courseId: string | null;
  materialId: string | null;
  entityId: string | null;
  active: boolean;
}

function check(ok: unknown): asserts ok {
  if (!ok) throw new Error("Invalid learning activity response");
}
function count(x: unknown) {
  return typeof x === "number" && Number.isSafeInteger(x) && x >= 0;
}
function text(x: unknown) { return typeof x === "string"; }
function optional(x: unknown) { return x === null || text(x); }
function png(x: unknown) {
  return typeof x === "string" && x.startsWith("data:image/png;base64,") && x.length < 3_000_000;
}
function profile(x: LocalProfile) {
  check(x && text(x.workspaceId) && text(x.nickname) && text(x.signature) && count(x.revision)
    && count(x.createdAt) && count(x.updatedAt) && (x.avatar === null || png(x.avatar)));
  return x;
}
function settings(x: StudySettings) {
  check(x && text(x.timezone) && count(x.startedAt) && count(x.generation)
    && typeof x.enabled === "boolean" && count(x.idleSeconds) && x.idleSeconds >= 60 && x.idleSeconds <= 900);
  return x;
}
function validCourse(row: StudyCourse) {
  return row && optional(row.courseId) && text(row.title) && typeof row.deleted === "boolean" &&
    [row.effectiveMs, row.activityCount, row.completedTasks, row.totalTasks].every(count)
    && (row.mastery === null || (Number.isFinite(row.mastery) && row.mastery >= 0 && row.mastery <= 1));
}
function validDay(day: StudyDay) {
  return day && text(day.day) && ["known","partial","unrecorded","future"].includes(day.coverage)
    && typeof day.hasManual === "boolean" && day.timeLevel <= 4 && day.activityLevel <= 4
    && [day.effectiveMs,day.activityCount,day.autoMs,day.manualExclusiveMs,day.manualRawMs,day.timeLevel,day.activityLevel].every(count)
    && day.effectiveMs === day.autoMs + day.manualExclusiveMs;
}
function validRecord(row: StudyRecord) {
  return row && text(row.id) && ["event","segment"].includes(row.recordType)
    && count(row.revision) && text(row.kind) && text(row.source) && typeof row.available === "boolean"
    && [row.courseId,row.courseTitle,row.entityId,row.entityType,row.materialId,row.note].every(optional)
    && Number.isSafeInteger(row.startMs) && Number.isSafeInteger(row.endMs)
    && row.endMs >= row.startMs && count(row.effectiveMs);
}
export async function getProfile() {
  return profile(await invoke<LocalProfile>("profile_get"));
}
export async function updateProfile(input: ProfileInput) {
  return profile(await invoke<LocalProfile>("profile_update", { input }));
}
export async function prepareAvatar(avatar: string) {
  const data = await invoke<string>("profile_avatar_prepare", { avatar });
  check(png(data));
  return data;
}
export async function getStudySettings() {
  return settings(await invoke<StudySettings>("study_capture_settings_get"));
}
export async function updateStudySettings(input: StudySettings) {
  const result = settings(await invoke<StudySettings>("study_capture_settings_update", { input }));
  window.dispatchEvent(new CustomEvent("knowstar-study-settings", { detail: result }));
  return result;
}
export async function studyPulse(input: StudyPulse) {
  const active = await invoke<boolean>("study_session_pulse", { input });
  check(typeof active === "boolean");
  if (input.action !== "start") window.dispatchEvent(new Event("knowstar-study-changed"));
  return active;
}
export async function studySummary(filter: StudyFilter) {
  const x = await invoke<StudySummary>("study_activity_summary", { filter });
  check(x && text(x.today) && text(x.timezone) && text(x.streakEnd)
    && [x.effectiveMs,x.activityCount,x.learningDays,x.streak,x.notes,x.attempts,x.reviews,x.focuses,x.artifacts,x.metricVersion].every(count)
    && Array.isArray(x.days) && x.days.every(validDay) && Array.isArray(x.courses) && x.courses.every(validCourse));
  return x;
}
export async function studyRecords(filter: StudyFilter, offset: number, limit: number) {
  const rows = await invoke<StudyRecord[]>("study_activity_records", { filter, offset, limit });
  check(Array.isArray(rows) && rows.every(validRecord));
  return rows;
}
export async function previewStudyManual(input: ManualInput) {
  const x = await invoke<ManualPreview>("study_manual_preview", { input });
  check(x && count(x.rawMs) && count(x.addedMs) && Array.isArray(x.conflicts) &&
    x.conflicts.every((c: StudyConflict) => c && optional(c.courseId) && optional(c.courseTitle)
      && Number.isSafeInteger(c.startMs) && Number.isSafeInteger(c.endMs)));
  return x;
}
export async function saveStudyManual(input: ManualInput, generation: number) {
  const id = await invoke<string>("study_manual_save", { input, generation });
  check(text(id) && id);
  return id;
}
export function deleteStudyRecord(input: DeleteInput, generation: number) {
  return invoke<void>("study_record_delete", { input, generation });
}
export async function clearStudyRecords(filter: StudyFilter, generation: number) {
  const rows = await invoke<number>("study_records_clear", { filter, generation });
  check(count(rows));
  return rows;
}
export async function importStudyHistory(generation: number) {
  const rows = await invoke<number>("study_history_import", { generation });
  check(count(rows));
  return rows;
}
export async function exportStudyRecords(filter: StudyFilter, format: "csv"|"json", includeNotes: boolean, generation: number) {
  const saved = await invoke<boolean>("study_activity_export", { filter, format, includeNotes, generation });
  check(typeof saved === "boolean");
  return saved;
}
export interface GrowthRow {
  courseId: string | null;
  courseTitle: string;
  kpId: string | null;
  kpTitle: string | null;
  mastery: number | null;
  evidence: number;
  previousEvidence: number;
  mistakes: number;
  previousMistakes: number;
  reviews: number;
  previousReviews: number;
}
export interface GoalSettings {
  enabled: boolean;
  weeklyMinutes: number;
  weeklyDays: number;
  achievements: boolean;
}
export interface GoalProgress {
  weekStart: string;
  weekEnd: string;
  effectiveMs: number;
  learningDays: number;
  badges: string[];
}

export async function studyGrowth(filter: StudyFilter) {
  const rows = await invoke<GrowthRow[]>("study_growth", { filter });
  check(Array.isArray(rows) && rows.every((r: GrowthRow) => r && optional(r.courseId) && text(r.courseTitle)
    && optional(r.kpId) && optional(r.kpTitle)
    && (r.mastery === null || (Number.isFinite(r.mastery) && r.mastery >= 0 && r.mastery <= 1))
    && [r.evidence,r.previousEvidence,r.mistakes,r.previousMistakes,r.reviews,r.previousReviews].every(count)));
  return rows;
}
function goals(input: GoalSettings) {
  check(input && typeof input.enabled === "boolean" && typeof input.achievements === "boolean"
    && count(input.weeklyDays) && input.weeklyDays >= 1 && input.weeklyDays <= 7
    && count(input.weeklyMinutes) && input.weeklyMinutes >= 5 && input.weeklyMinutes <= 10080);
  return input;
}
export async function getStudyGoals() {
  return goals(await invoke<GoalSettings>("study_goals_get"));
}
export async function saveStudyGoals(input: GoalSettings, generation: number) {
  return goals(await invoke<GoalSettings>("study_goals_save", { input, generation }));
}
export async function studyGoalProgress(filter: StudyFilter) {
  const data = await invoke<GoalProgress>("study_goal_progress", { filter });
  check(data && text(data.weekStart) && text(data.weekEnd) && count(data.effectiveMs)
    && count(data.learningDays) && Array.isArray(data.badges) && data.badges.every(text));
  return data;
}
export async function exportStudyReport(filter: StudyFilter, format: "png"|"html", language: string, generation: number) {
  const png = format === "png"
    ? (await import("./studyReportImage")).studyReportImage(await studySummary(filter),filter,language)
    : null;
  const result = await invoke<boolean>("study_report_export", { filter, format, language, generation, png });
  check(typeof result === "boolean");
  return result;
}
