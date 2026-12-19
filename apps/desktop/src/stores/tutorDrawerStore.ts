import { create } from "zustand";
import type { TutorScopeType } from "@/lib/ipc";

export interface TutorContext {
  scopeType: TutorScopeType;
  scopeId?: string | null;
  materialId?: string | null;
  kpId?: string | null;
  mistakeId?: string | null;
  artifactId?: string | null;
  page?: number | null;
  sectionTitle?: string | null;
  selectionText?: string | null;
  label?: string | null;
}

export const SMART_SKILL_STORAGE_KEY = "knowstar.smartSkillMode";

function readPersistedSmartSkillMode(fallback = false): boolean {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return fallback;
    }
    const raw = window.localStorage.getItem(SMART_SKILL_STORAGE_KEY);
    if (raw === "true") return true;
    if (raw === "false") return false;
    return false;
  } catch {
    return fallback;
  }
}

function writePersistedSmartSkillMode(enabled: boolean): void {
  try {
    if (typeof window !== "undefined") {
      window.localStorage?.setItem(SMART_SKILL_STORAGE_KEY, enabled ? "true" : "false");
    }
  } catch {
    // Ignore storage access errors
  }
}

interface TutorDrawerState {
  isOpen: boolean;
  context: TutorContext;
  selectedSessionId: string | null;
  draftPrompt: string;
  smartSkillMode: boolean;
  openTutor: (
    ctx?: TutorContext,
    opts?: { sessionId?: string | null; draftPrompt?: string },
  ) => void;
  closeTutor: () => void;
  setContext: (ctx: TutorContext) => void;
  selectSession: (sessionId: string | null) => void;
  setDraftPrompt: (prompt: string) => void;
  setSmartSkillMode: (enabled: boolean) => void;
  hydrateSmartSkillMode: () => void;
}

const DEFAULT_CONTEXT: TutorContext = {
  scopeType: "global",
  scopeId: null,
  materialId: null,
  kpId: null,
  mistakeId: null,
  artifactId: null,
  page: null,
  sectionTitle: null,
  selectionText: null,
  label: null,
};

function isSameScope(a: TutorContext, b: TutorContext): boolean {
  return (
    a.scopeType === b.scopeType &&
    (a.scopeId ?? null) === (b.scopeId ?? null) &&
    (a.materialId ?? null) === (b.materialId ?? null) &&
    (a.kpId ?? null) === (b.kpId ?? null) &&
    (a.mistakeId ?? null) === (b.mistakeId ?? null) &&
    (a.artifactId ?? null) === (b.artifactId ?? null)
  );
}

export const useTutorDrawerStore = create<TutorDrawerState>((set) => ({
  isOpen: false,
  context: DEFAULT_CONTEXT,
  selectedSessionId: null,
  draftPrompt: "",
  smartSkillMode: readPersistedSmartSkillMode(),
  openTutor: (ctx, opts) =>
    set((state) => {
      const nextContext = ctx ?? state.context;
      const scopeChanged = ctx ? !isSameScope(state.context, ctx) : false;
      const nextSessionId =
        opts?.sessionId !== undefined
          ? opts.sessionId
          : scopeChanged
            ? null
            : state.selectedSessionId;
      return {
        isOpen: true,
        context: nextContext,
        selectedSessionId: nextSessionId,
        draftPrompt: opts?.draftPrompt ?? state.draftPrompt,
        smartSkillMode: readPersistedSmartSkillMode(state.smartSkillMode),
      };
    }),
  closeTutor: () => set({ isOpen: false }),
  setContext: (context) => set({ context }),
  selectSession: (selectedSessionId) => set({ selectedSessionId }),
  setDraftPrompt: (draftPrompt) => set({ draftPrompt }),
  setSmartSkillMode: (enabled) => {
    writePersistedSmartSkillMode(enabled);
    set({ smartSkillMode: enabled });
  },
  hydrateSmartSkillMode: () =>
    set((state) => {
      const next = readPersistedSmartSkillMode(state.smartSkillMode);
      return state.smartSkillMode === next ? state : { smartSkillMode: next };
    }),
}));
