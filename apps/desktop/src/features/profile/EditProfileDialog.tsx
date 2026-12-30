import { useRef, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Camera, Check } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Label, Textarea } from "@/components/ui/form";
import { prepareAvatar, updateProfile, type LocalProfile } from "@/lib/profileIpc";
import { ProfileAvatar, profileKey } from "./ProfileAvatar";
import { Alert, ProfileDialog } from "./ProfileDialog";
import { studyError } from "./format";

async function readAvatar(file: File) {
  if (file.size > 5 * 1024 * 1024 || !["image/png", "image/jpeg", "image/webp"].includes(file.type)) {
    throw { code: "profile_avatar" };
  }
  const image = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject({ code: "profile_avatar" });
    reader.readAsDataURL(file);
  });
  return prepareAvatar(image);
}

export function EditProfileDialog({ profile, generation, close }: {
  profile: LocalProfile; generation: number; close: () => void;
}) {
  const qc = useQueryClient();
  const { t } = useTranslation();
  // Pin the revision that populated the draft even if another window saves.
  const [original] = useState(profile);
  const [nickname, setNickname] = useState(original.nickname);
  const [signature, setSignature] = useState(original.signature);
  const [avatar, setAvatar] = useState(original.avatar);
  const input = useRef<HTMLInputElement>(null);
  const photo = useMutation({ mutationFn: readAvatar, onSuccess: setAvatar, gcTime: 0 });
  const save = useMutation({
    mutationFn: () => updateProfile({
      nickname: nickname.trim(), signature: signature.trim(), avatar,
      expectedRevision: original.revision, generation,
    }),
    onSuccess: saved => { qc.setQueryData(profileKey, saved); close(); },
    onError: () => { void qc.invalidateQueries({ queryKey: profileKey }); },
    gcTime: 0,
  });
  const invalid = !nickname.trim() || [...nickname.trim()].length > 24 ||
    [...signature].length > 120 || /\p{Cc}/u.test(nickname + signature);
  const error = photo.error ?? save.error;
  return <ProfileDialog title={t("profile.editTitle")} close={close} pending={save.isPending} footer={<>
    <Button variant="ghost" onClick={close} disabled={save.isPending}>{t("common.cancel")}</Button>
    <Button disabled={invalid || save.isPending || photo.isPending} onClick={() => save.mutate()}>
      <Check />{t("profile.saveProfile")}
    </Button>
  </>}>
    <fieldset disabled={save.isPending} className="min-w-0 space-y-4">
      <div className="flex flex-wrap items-center gap-4">
        <ProfileAvatar avatar={avatar} />
        <div className="min-w-0 flex-1 basis-56 space-y-2">
          <input ref={input} type="file" aria-label={t("profile.choose")} accept="image/png,image/jpeg,image/webp"
            hidden onChange={e => {
              const file = e.currentTarget.files?.[0];
              e.currentTarget.value = "";
              if (file) photo.mutate(file);
            }} />
          <div className="flex flex-wrap gap-1">
            <Button variant="outline" size="sm" onClick={() => input.current?.click()} disabled={photo.isPending}>
              <Camera />{t("profile.choose")}
            </Button>
            <Button variant="ghost" size="sm" disabled={photo.isPending}
              onClick={() => { photo.reset(); setAvatar(null); }}>{t("profile.reset")}</Button>
          </div>
          <p className="text-xs text-muted-foreground">{t("profile.photoHint")}</p>
        </div>
      </div>
      <Label className="grid gap-1.5">{t("profile.name")}
        <Input value={nickname} onChange={e => setNickname(e.target.value)} autoComplete="off" />
      </Label>
      <Label className="grid gap-1.5">{t("profile.signature")}
        <Textarea rows={3} value={signature} onChange={e => setSignature(e.target.value)} />
      </Label>
    </fieldset>
    <p className="text-xs text-muted-foreground">{t("profile.privacy")}</p>
    {invalid ? <Alert>{t("profile.profile_invalid")}</Alert> : error ? <Alert>{studyError(t, error)}</Alert> : null}
  </ProfileDialog>;
}
