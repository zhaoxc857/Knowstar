import type { QueryClient } from "@tanstack/react-query";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { DisplayTutorTurn } from "./TutorChatPane";

type Draft = { input: string; recalled: DisplayTutorTurn | null };

// Drawer and full page share drafts for the lifetime of this workspace.
// Keep unsent questions and excerpts out of persistent browser storage.
const drafts = new WeakMap<QueryClient, Map<string, StoreApi<Draft>>>();

export function tutorDraft(client: QueryClient, sessionId: string | null) {
  const sessions = drafts.get(client) ?? new Map<string, StoreApi<Draft>>();
  const existing = sessionId && sessions.get(sessionId);
  if (existing) return existing;
  const draft = createStore<Draft>(() => ({ input: "", recalled: null }));
  if (sessionId) {
    sessions.set(sessionId, draft);
    drafts.set(client, sessions);
  }
  return draft;
}

export function dropTutorDraft(client: QueryClient, sessionId: string) {
  drafts.get(client)?.delete(sessionId);
}
