import { useEffect, useEffectEvent } from "react";
import { saveTutorModel } from "./useTutorModel";
import { dropTutorDraft } from "./tutorDrafts";
import { dropAgentDraft } from "@/features/workspaceAgent/agentDraft";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { SkillAddonSelectorProps } from "@/components/SkillAddonSelector";
import { useErrorText } from "@/lib/errors";
import { api, type TutorScopeType } from "@/lib/ipc";
import {
  SMART_SKILL_STORAGE_KEY,
  useTutorDrawerStore,
} from "@/stores/tutorDrawerStore";

export type AddonSelectorScopeKind = NonNullable<SkillAddonSelectorProps["scopeKind"]>;

/**
 * Maps a Tutor session/context scope into a valid `SkillAddonSelector` `scopeKind`
 * (or `undefined` for unscoped / entity-level scopes).
 */
export function toAddonSelectorScopeKind(
  scopeType?: TutorScopeType | null,
): AddonSelectorScopeKind | undefined {
  if (
    scopeType === "course" ||
    scopeType === "plan" ||
    scopeType === "material"
  ) {
    return scopeType;
  }
  return undefined;
}

/**
 * Subscribes to reactive `smartSkillMode` in `useTutorDrawerStore` while hydrating
 * pre-mount or cross-window `localStorage` changes (`"knowstar.smartSkillMode"`).
 */
export function useSmartSkillModeSync(): {
  smartSkillMode: boolean;
  setSmartSkillMode: (enabled: boolean) => void;
} {
  const smartSkillMode = useTutorDrawerStore((s) => s.smartSkillMode);
  const setSmartSkillMode = useTutorDrawerStore((s) => s.setSmartSkillMode);
  const hydrateSmartSkillMode = useTutorDrawerStore((s) => s.hydrateSmartSkillMode);

  useEffect(() => {
    hydrateSmartSkillMode();
    if (typeof window === "undefined") return;
    const handleStorage = (e: StorageEvent) => {
      if (e.key === null || e.key === SMART_SKILL_STORAGE_KEY) {
        hydrateSmartSkillMode();
      }
    };
    window.addEventListener("storage", handleStorage);
    return () => window.removeEventListener("storage", handleStorage);
  }, [hydrateSmartSkillMode]);

  return { smartSkillMode, setSmartSkillMode };
}

export interface UseDeleteTutorSessionMutationOptions {
  activeSessionId: string | null;
  onMutateClearError?: () => void;
  onDeletedActive: (deletedId: string) => void;
  onAfterDelete?: (deletedId: string) => void;
  onErrorMessage?: (message: string) => void;
}

/**
 * Shared `tutorSessionDelete` React Query mutation used by both `TutorDrawer` and `PlaygroundPage`.
 */
export function useDeleteTutorSessionMutation({
  activeSessionId,
  onMutateClearError,
  onDeletedActive,
  onAfterDelete,
  onErrorMessage,
}: UseDeleteTutorSessionMutationOptions) {
  const qc = useQueryClient();
  const errorText = useErrorText();

  // Both chat surfaces can be open. Use the current selection at completion
  // even if the user switched conversations while the deletion was pending.
  const notifyActive = useEffectEvent((id: string) => {
    if (activeSessionId === id) onDeletedActive(id);
  });
  useEffect(() => {
    const onDeleted = (event: Event) => notifyActive((event as CustomEvent<string>).detail);
    window.addEventListener("knowstar:tutor-session-deleted", onDeleted);
    return () => window.removeEventListener("knowstar:tutor-session-deleted", onDeleted);
  }, []);

  return useMutation({
    mutationFn: (sessionId: string) => api.tutorSessionDelete(sessionId),
    onMutate: () => {
      onMutateClearError?.();
    },
    onSuccess: async (_void, deletedId) => {
      saveTutorModel(deletedId, null);
      dropTutorDraft(qc, deletedId);
      dropAgentDraft(qc, deletedId);
      qc.removeQueries({ queryKey: ["workspaceAgentRuns", deletedId] });
      window.dispatchEvent(new CustomEvent("knowstar:tutor-session-deleted", { detail: deletedId }));
      await qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      qc.removeQueries({ queryKey: ["tutorSession", deletedId] });
      onAfterDelete?.(deletedId);
    },
    onError: (err) => {
      onErrorMessage?.(errorText(err));
    },
  });
}
