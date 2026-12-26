import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { firstUnsavedMaterial, flushNotes } from "./noteSession";

export function QuickNoteExitGuard() {
  const { t } = useTranslation();
  const [draft, setDraft] = useState<string>();

  useEffect(() => {
    let active = true;
    let saving = false;
    // Tauri awaits this handler and destroys the window unless close is prevented.
    const registration = getCurrentWindow().onCloseRequested(async event => {
      if (!active || saving) {
        event.preventDefault();
        return;
      }
      saving = true;
      try {
        const saved = await flushNotes();
        const id = firstUnsavedMaterial();
        if (active && saved && !id) return;
        event.preventDefault();
        if (active) setDraft(id);
      } finally {
        saving = false;
      }
    }).catch(error => console.error("Could not register the quick note close handler", error));
    return () => {
      active = false;
      void registration.then(unlisten => unlisten?.());
    };
  }, []);

  return <ConfirmModal isOpen={!!draft} variant="default" title={t("quickNotes.exitTitle")}
    description={t("quickNotes.exitWarning")} confirmLabel={t("quickNotes.openDraft")}
    onCancel={() => setDraft(undefined)}
    onConfirm={() => {
      if (draft) window.location.hash = "/notes?material=" + encodeURIComponent(draft);
      setDraft(undefined);
    }} />;
}
