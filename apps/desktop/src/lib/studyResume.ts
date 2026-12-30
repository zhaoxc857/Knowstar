import { useQuery } from "@tanstack/react-query";
import { useMemo, useSyncExternalStore } from "react";
import { api } from "./ipc";

// Never share a fallback bucket while app_info is loading or unavailable.
export function useWorkspaceInfo() {
  return useQuery({
    queryKey: ["app-info"],
    queryFn: async () => (await api.appInfo()) ?? null,
    staleTime: Infinity,
    retry: false,
  });
}

export function useWorkspaceKey(): string | null {
  return useWorkspaceInfo().data?.dataDir || null;
}

export interface ReadingPosition {
  materialId: string;
  sourceHash: string;
  title: string;
  courseId: string;
  kind: string;
  page: number;
  totalPages: number;
  sectionId?: string | null;
  scrollRatio?: number;
  updatedAt: number;
}

export interface PracticePosition {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  title: string;
  questionId: string;
  questionIds: string[];
  href: string;
  retestBatchId?: string | null;
  kpId?: string | null;
  updatedAt: number;
}

function key(workspace: string, slot: string, id?: string) {
  return "knowstar.resume.v1:" + JSON.stringify([workspace, slot, id]);
}

function validId(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0 && !/[\\/?#]/.test(value) && value !== "." && value !== "..";
}

function validReading(item: ReadingPosition) {
  return validId(item?.materialId) && typeof item.sourceHash === "string" && typeof item.title === "string" &&
    typeof item.courseId === "string" && typeof item.kind === "string" && Number.isFinite(item.updatedAt) &&
    Number.isSafeInteger(item.page) && item.page >= 1 && Number.isSafeInteger(item.totalPages) && item.totalPages >= 0 &&
    (!item.totalPages || item.page <= item.totalPages) && (item.sectionId == null || validId(item.sectionId)) &&
    (item.scrollRatio === undefined || (Number.isFinite(item.scrollRatio) && item.scrollRatio >= 0 && item.scrollRatio <= 1));
}

export function readReading(workspace: string | null, materialId?: string): ReadingPosition | null {
  if (!workspace) return null;
  try {
    const id = materialId ?? localStorage.getItem(key(workspace, "latest"));
    if (!validId(id)) return null;
    const record = JSON.parse(localStorage.getItem(key(workspace, "book", id)) ?? "null");
    return validReading(record) && record.materialId === id ? record : null;
  } catch { return null; }
}

export function saveReading(workspace: string | null, position: Omit<ReadingPosition, "updatedAt">): boolean {
  const record = { ...position, updatedAt: Date.now() };
  if (!workspace || !validReading(record)) return false;
  try {
    localStorage.setItem(key(workspace, "book", record.materialId), JSON.stringify(record));
    localStorage.setItem(key(workspace, "latest"), record.materialId);
    return true;
  } catch { return false; }
}

// Only accept an internal practice route for the persisted scope and current question.
function validPractice(item: PracticePosition) {
  if (!validId(item?.scopeId) || !validId(item.questionId) || !Array.isArray(item.questionIds) ||
      !item.questionIds.every(validId) || !item.questionIds.includes(item.questionId) ||
      typeof item.href !== "string" || typeof item.title !== "string" || !Number.isFinite(item.updatedAt)) return false;
  const [path, query] = item.href.split("?");
  const params = new URLSearchParams(query);
  if (params.get("tab") !== "practice" || params.get("resume") !== "1" ||
      params.get("questionId") !== item.questionId || item.href.includes("#")) return false;
  const id = encodeURIComponent(item.scopeId);
  if (item.scopeKind === "plan") return path === "/plans/" + id;
  if (item.scopeKind === "course") return path === "/courses/" + id;
  return item.scopeKind === "material" && params.get("materialId") === item.scopeId &&
    (path === "/files" || /^\/courses\/[\w-]+$/.test(path));
}

const PRACTICE_CHANGED = "knowstar:practice-position";

function practiceSnapshot(workspace: string | null) {
  if (!workspace) return null;
  try { return localStorage.getItem(key(workspace, "practice")); } catch { return null; }
}

function parsePractice(raw: string | null): PracticePosition | null {
  try {
    const record = JSON.parse(raw ?? "null");
    return validPractice(record) ? record : null;
  } catch { return null; }
}

export function readPractice(workspace: string | null) {
  return parsePractice(practiceSnapshot(workspace));
}

function onPracticeChange(refresh: () => void) {
  window.addEventListener(PRACTICE_CHANGED, refresh);
  window.addEventListener("storage", refresh);
  return () => {
    window.removeEventListener(PRACTICE_CHANGED, refresh);
    window.removeEventListener("storage", refresh);
  };
}

// A submission may finish after leaving the quiz. Home follows updates, while
// the quiz itself keeps the starting group stable as its current question changes.
export function useLatestPractice(workspace: string | null) {
  const raw = useSyncExternalStore(onPracticeChange, () => practiceSnapshot(workspace));
  return useMemo(() => parsePractice(raw), [raw]);
}

export function savePractice(workspace: string | null, position: Omit<PracticePosition, "updatedAt">): boolean {
  const record = { ...position, updatedAt: Date.now() };
  if (!workspace || !validPractice(record)) return false;
  try {
    localStorage.setItem(key(workspace, "practice"), JSON.stringify(record));
    window.dispatchEvent(new Event(PRACTICE_CHANGED));
    return true;
  } catch { return false; }
}

export function clearPractice(workspace: string | null, questionId: string) {
  if (!workspace || readPractice(workspace)?.questionId !== questionId) return;
  try {
    localStorage.removeItem(key(workspace, "practice"));
    window.dispatchEvent(new Event(PRACTICE_CHANGED));
  } catch { /* Storage was disabled. */ }
}
