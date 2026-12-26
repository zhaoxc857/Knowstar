import { Channel } from "@tauri-apps/api/core";
import { invokeCommand as invoke } from "./invoke";
import type { ExportToolsStatus } from "@/lib/ipc";

export type ExportToolName = "pandoc" | "typst";

export interface ExportToolDownloadProgress {
  tool: string;
  stage: "downloading" | "verifying" | "ready" | string;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number;
}

export function exportDownloadTools(
  params?: { tools?: ExportToolName[]; force?: boolean },
  onProgress?: (ev: ExportToolDownloadProgress) => void,
): Promise<ExportToolsStatus> {
  const channel = new Channel<ExportToolDownloadProgress>();
  if (onProgress) {
    channel.onmessage = onProgress;
  }
  return invoke<ExportToolsStatus>("export_download_tools", {
    tools: params?.tools ?? null,
    force: params?.force ?? false,
    onEvent: channel,
  });
}

export function exportCancelDownload(): Promise<boolean> {
  return invoke<boolean>("export_cancel_download");
}
