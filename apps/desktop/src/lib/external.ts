import { invoke } from "@tauri-apps/api/core";

const GITHUB_HTTPS_RE = /^https:\/\/github\.com\//;

/**
 * Validates that an external attribution URL points strictly to https://github.com/.
 */
export function isSafeGitHubUrl(url: string | null | undefined): url is string {
  if (!url || !GITHUB_HTTPS_RE.test(url)) return false;
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:" && parsed.hostname === "github.com";
  } catch {
    return false;
  }
}

/**
 * Opens a verified GitHub URL via Tauri's opener plugin with a safe anchor fallback
 * for non-Tauri browser environments. Kept outside `ipc.ts` so the static Tauri
 * command parity check only inspects KnowStar's own commands.
 */
export async function openExternalGitHubUrl(url: string): Promise<boolean> {
  if (!isSafeGitHubUrl(url)) return false;
  try {
    await invoke("plugin:opener|open_url", { url });
    return true;
  } catch {
    if (typeof document !== "undefined") {
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.target = "_blank";
      anchor.rel = "noopener noreferrer";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      return true;
    }
    return false;
  }
}

/**
 * Validates that an academic paper / DOI / PDF external link uses only http: or https:.
 */
export function isSafePaperUrl(url: string | null | undefined): url is string {
  if (!url || !url.trim()) return false;
  try {
    const parsed = new URL(url.trim());
    return parsed.protocol === "https:" || parsed.protocol === "http:";
  } catch {
    return false;
  }
}

/**
 * Opens a validated academic paper URL via Tauri's opener plugin with a safe anchor fallback
 * for non-Tauri browser environments. Kept outside `ipc.ts`.
 */
export async function openExternalPaperUrl(url: string): Promise<boolean> {
  if (!isSafePaperUrl(url)) return false;
  const normalized = url.trim();
  try {
    await invoke("plugin:opener|open_url", { url: normalized });
    return true;
  } catch {
    if (typeof document !== "undefined") {
      const anchor = document.createElement("a");
      anchor.href = normalized;
      anchor.target = "_blank";
      anchor.rel = "noopener noreferrer";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      return true;
    }
    return false;
  }
}
