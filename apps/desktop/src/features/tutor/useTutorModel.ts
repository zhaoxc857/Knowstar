import { useEffect, useMemo, useState } from "react";
import { create } from "zustand";
import type { ModelRef } from "@/lib/ipc";

// Synchronous updates matter when Enter to select is immediately followed by Send.
const useChoices = create<Record<string, ModelRef | null>>(() => ({}));
const storageKey = (id: string) => "knowstar.tutorModel." + id;

// Only explicit choices are pinned. A conversation's creation model can be
// stale, and must not override subsequent changes to the role in Settings.
function readChoice(id: string): ModelRef | null {
  try {
    const ref = JSON.parse(localStorage.getItem(storageKey(id)) ?? "null");
    if (typeof ref?.providerId === "string" && ref.providerId && typeof ref.model === "string" && ref.model) {
      return { providerId: ref.providerId, model: ref.model };
    }
  } catch {
    // Storage may be unavailable in a restricted webview.
  }
  return null;
}

export function saveTutorModel(id: string, model: ModelRef | null) {
  useChoices.setState({ [storageKey(id)]: model });
  try {
    if (model) localStorage.setItem(storageKey(id), JSON.stringify(model));
    else localStorage.removeItem(storageKey(id));
  } catch {
    // Both tutor surfaces can still share the in-memory choice.
  }
}

export function useTutorModel(id: string | null, scope: string, fallback?: ModelRef) {
  const [draft, setDraft] = useState<ModelRef | null>(null);
  useEffect(() => setDraft(null), [id, scope]);
  const stored = useMemo(() => id ? readChoice(id) : null, [id]);
  const current = useChoices((state) => id ? state[storageKey(id)] : undefined);
  const choice = id ? (current === undefined ? stored : current) : draft;
  return {
    model: choice ?? fallback,
    pinned: Boolean(choice),
    choose: (next: ModelRef | null) => id ? saveTutorModel(id, next) : setDraft(next),
    resetDraft: () => setDraft(null),
    onCreated: (sessionId: string) => {
      if (draft) saveTutorModel(sessionId, draft);
    },
  };
}
