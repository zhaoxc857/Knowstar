import { create } from "zustand";
import type { TutorScopeType } from "@/lib/ipc";

export interface TutorContext {
  scopeType: TutorScopeType;
  scopeId?: string | null;
  materialId?: string | null;
  materialRevision?: string | null;
  selectionRect?: { x: number; y: number; width: number; height: number };
  kpId?: string | null;
  mistakeId?: string | null;
  artifactId?: string | null;
  page?: number | null;
  sectionTitle?: string | null;
  selectionText?: string | null;
  label?: string | null;
}

export const SMART_SKILL_STORAGE_KEY = "knowstar.smartSkillMode";
export const TUTOR_PANEL_WIDTH_STORAGE_KEY = "knowstar.tutorPanelWidth";
export const DEFAULT_TUTOR_PANEL_WIDTH = 400;
export const MIN_TUTOR_PANEL_WIDTH = 320;
export const MAX_TUTOR_PANEL_WIDTH = 640;

export function clampTutorPanelWidth(width: number): number {
  if (!Number.isFinite(width)) return DEFAULT_TUTOR_PANEL_WIDTH;
  return Math.min(MAX_TUTOR_PANEL_WIDTH, Math.max(MIN_TUTOR_PANEL_WIDTH, Math.round(width)));
}

function readPersistedPanelWidth(fallback = DEFAULT_TUTOR_PANEL_WIDTH): number {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return fallback;
    }
    const raw = window.localStorage.getItem(TUTOR_PANEL_WIDTH_STORAGE_KEY);
    if (!raw) return fallback;
    const parsed = Number.parseInt(raw, 10);
    if (!Number.isFinite(parsed)) return fallback;
    return clampTutorPanelWidth(parsed);
  } catch {
    return fallback;
  }
}

function writePersistedPanelWidth(width: number): void {
  try {
    if (typeof window !== "undefined") {
      window.localStorage?.setItem(TUTOR_PANEL_WIDTH_STORAGE_KEY, String(clampTutorPanelWidth(width)));
    }
  } catch {
    // Ignore storage access errors
  }
}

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
  panelWidth: number;
  context: TutorContext;
  readerContext: TutorContext | null;
  selectedSessionId: string | null;
  draftPrompt: string;
  beforePrompt?: TutorContext;
  smartSkillMode: boolean;
  openTutor: (
    ctx?: TutorContext,
    opts?: { sessionId?: string | null; draftPrompt?: string },
  ) => void;
  closeTutor: () => void;
  toggleTutor: (ctx?: TutorContext) => void;
  setPanelWidth: (width: number) => void;
  resetPanelWidth: () => void;
  setContext: (ctx: TutorContext) => void;
  setReaderContext: (ctx: TutorContext | null) => void;
  selectSession: (sessionId: string | null) => void;
  finishDraftPrompt: (keepDraft?: boolean) => void;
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

export function isSameTutorScope(a: TutorContext, b: TutorContext): boolean {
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
  panelWidth: readPersistedPanelWidth(),
  context: DEFAULT_CONTEXT,
  readerContext: null,
  selectedSessionId: null,
  draftPrompt: "",
  smartSkillMode: readPersistedSmartSkillMode(),
  openTutor: (ctx, opts) =>
    set((state) => {
      const nextContext = ctx ?? state.context;
      const scopeChanged = !isSameTutorScope(state.context, nextContext);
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
        draftPrompt: opts?.draftPrompt ?? "",
        beforePrompt: opts?.draftPrompt && !scopeChanged
          ? state.beforePrompt ?? state.context : undefined,
        smartSkillMode: readPersistedSmartSkillMode(state.smartSkillMode),
      };
    }),
  closeTutor: () => set({ isOpen: false }),
  toggleTutor: (ctx) =>
    set((state) => {
      if (state.isOpen) {
        return { isOpen: false };
      }
      // The title bar has no explicit context. Prefer the mounted reader's page.
      const nextContext = ctx ?? state.readerContext ?? state.context;
      const scopeChanged = !isSameTutorScope(state.context, nextContext);
      const samePage = !scopeChanged && state.context.page === nextContext.page;
      return {
        isOpen: true,
        context: !ctx && samePage ? state.context : nextContext,
        selectedSessionId: scopeChanged ? null : state.selectedSessionId,
        ...((!samePage || ctx) && { draftPrompt: "", beforePrompt: undefined }),
        smartSkillMode: readPersistedSmartSkillMode(state.smartSkillMode),
      };
    }),
  setPanelWidth: (width) => {
    const clamped = clampTutorPanelWidth(width);
    writePersistedPanelWidth(clamped);
    set({ panelWidth: clamped });
  },
  resetPanelWidth: () => {
    writePersistedPanelWidth(DEFAULT_TUTOR_PANEL_WIDTH);
    set({ panelWidth: DEFAULT_TUTOR_PANEL_WIDTH });
  },
  setContext: (context) => set({ context, draftPrompt: "", beforePrompt: undefined }),
  setReaderContext: (readerContext) =>
    set((state) => {
      // Scrolling must not open the drawer or replace a conversation in another scope.
      if (!readerContext || !isSameTutorScope(state.context, readerContext)) {
        return { readerContext };
      }
      // Refreshing the outline is not a page turn. Keep an explicitly opened
      // annotation from another page until the user actually moves.
      const samePage = state.context.page === readerContext.page;
      if (!samePage && state.readerContext?.page === readerContext.page && state.context.selectionText) {
        return { readerContext };
      }
      return {
        readerContext,
        ...(!samePage && { draftPrompt: "", beforePrompt: undefined }),
        context: {
          ...readerContext,
          selectionText: samePage ? state.context.selectionText : null,
          ...(samePage && state.context.selectionRect && { selectionRect: state.context.selectionRect }),
        },
      };
    }),
  selectSession: (selectedSessionId) => set({ selectedSessionId, draftPrompt: "", beforePrompt: undefined }),
  finishDraftPrompt: (keepDraft) => set(state => ({
    draftPrompt: "",
    beforePrompt: undefined,
    ...(keepDraft && { context: state.beforePrompt ?? { ...state.context, selectionText: null } }),
  })),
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
