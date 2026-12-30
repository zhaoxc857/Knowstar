import { useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { save } from "@tauri-apps/plugin-dialog";
import { backupSyncApi } from "@/lib/backupSyncIpc";
import { useErrorText } from "@/lib/errors";
import { Input } from "./ui/form";
import { Button } from "./ui/button";

export const updateSnapshotKey = ["update", "snapshot"] as const;

interface RecoveryProps {
  version: string;
  disabled: boolean;
  onLock: (value: boolean) => void;
}

// The export is opt-in. Neither the path nor the passphrase is persisted in
// browser storage. Installing always requires a separate deliberate action.
export function UpdateRecovery({ version, disabled, onLock }: RecoveryProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [open, setOpen] = useState(false);
  const { isPending: busy, mutate } = useMutation({
    mutationKey: updateSnapshotKey,
    mutationFn: snapshot,
    networkMode: "always",
    gcTime: 0,
    retry: false,
  });
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [error, setError] = useState("");
  const [verified, setVerified] = useState("");
  function reset() {
    setOpen(false);
    setPassword("");
    setConfirm("");
    setError("");
    onLock(false);
  }

  async function snapshot() {
    if (busy || disabled) return;
    if (!password || password !== confirm) {
      setError(t(password ? "settings.backupSync.passphraseMismatch" : "settings.backupSync.passphraseRequired"));
      return;
    }
    setError("");
    try {
      const destination = await save({
        defaultPath: `KnowStar-${version}-${new Date().toISOString().replace(/[:.]/g, "-")}.ksbackup`,
        filters: [{ name: t("settings.backupSync.filterName"), extensions: ["ksbackup"] }],
      });
      if (!destination?.trim()) return;
      const result = await backupSyncApi.exportSnapshot(destination, password, true);
      const checked = await backupSyncApi.inspectSnapshot(result.outputPath, password);
      if (!checked.files.length || JSON.stringify(checked) !== JSON.stringify(result.manifest)) {
        setError(t("settings.recovery.failed"));
        return;
      }
      setVerified(result.outputPath);
      reset();
    } catch (err) {
      setError(errorText(err));
    }
  }

  return (
    <div className="space-y-2 text-xs">
      {verified && <p data-testid="update-verified" role="status" className="break-all font-medium">
        {t("settings.recovery.verified", { path: verified })}
      </p>}
      <p className="text-muted-foreground">{t("settings.recovery.hint")}</p>
      {!open ? (
        <Button variant="outline" size="sm" disabled={disabled} data-testid="update-prepare"
          onClick={() => { setOpen(true); onLock(true); setVerified(""); }}>
          {t("settings.recovery.prepare")}
        </Button>
      ) : (
        <fieldset className="space-y-2" disabled={busy || disabled}>
          <div className="grid gap-2 sm:grid-cols-2">
            <Input type="password" data-testid="update-password" autoComplete="new-password"
              aria-label={t("settings.backupSync.passphrase")} placeholder={t("settings.backupSync.passphrase")}
              value={password} onChange={event => setPassword(event.target.value)} />
            <Input type="password" data-testid="update-confirm" autoComplete="new-password"
              aria-label={t("settings.backupSync.confirmPassphrase")} placeholder={t("settings.backupSync.confirmPassphrase")}
              value={confirm} onChange={event => setConfirm(event.target.value)} />
          </div>
          {error && <p role="alert" className="text-destructive">{error}</p>}
          <div className="flex flex-wrap gap-2">
            <Button size="sm" data-testid="update-snapshot" onClick={() => mutate()}>
              {t(busy ? "settings.recovery.busy" : "settings.recovery.save")}
            </Button>
            <Button size="sm" variant="ghost" onClick={reset}>{t("common.cancel")}</Button>
          </div>
        </fieldset>
      )}
    </div>
  );
}
