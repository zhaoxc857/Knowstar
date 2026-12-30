import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { getProfile } from "@/lib/profileIpc";
import { cn } from "@/lib/utils";

export const profileKey = ["localProfile"] as const;

export function useLocalProfile() {
  return useQuery({ queryKey: profileKey, queryFn: getProfile, retry: false, refetchOnMount: "always", refetchOnWindowFocus: true });
}

export function ProfileAvatar({ avatar, compact }: { avatar?: string | null; compact?: boolean }) {
  const { t } = useTranslation();
  const src = avatar?.startsWith("data:image/png;base64,") ? avatar : null;
  return <img src={src || "/logo.svg"} alt={compact ? "" : t("profile.avatar")} draggable={false}
    className={cn("shrink-0 rounded-full bg-primary/8 object-cover ring-1 ring-foreground/8",
      compact ? "-mx-1 size-[26px] max-w-none" : "size-[4.5rem]", !src && (compact ? "p-0.5" : "p-3"))} />;
}

export function SidebarAvatar() {
  const { data } = useLocalProfile();
  return <ProfileAvatar compact avatar={data?.avatar} />;
}
