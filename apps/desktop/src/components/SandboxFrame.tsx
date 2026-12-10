import { useCallback, useEffect, useRef } from "react";
import { getSandboxArtifactUrl, type SandboxRuntimeError } from "@/lib/ipc";
import { useDocumentDark } from "@/lib/useDocumentDark";
import { cn } from "@/lib/utils";

export interface SandboxFrameProps {
  artifactId: string;
  title?: string;
  theme?: "light" | "dark";
  className?: string;
  onRuntimeError?: (error: SandboxRuntimeError) => void;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

export function SandboxFrame({
  artifactId,
  title = "Interactive Sandbox",
  theme,
  className,
  onRuntimeError,
}: SandboxFrameProps) {
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const onRuntimeErrorRef = useRef(onRuntimeError);
  onRuntimeErrorRef.current = onRuntimeError;

  const isDark = useDocumentDark(theme);
  const effectiveTheme: "light" | "dark" = isDark ? "dark" : "light";

  const initialThemeRef = useRef<{ artifactId: string; param: "light" | "dark" | undefined }>({
    artifactId,
    param: theme ?? (isDark ? "dark" : undefined),
  });
  if (initialThemeRef.current.artifactId !== artifactId) {
    initialThemeRef.current = {
      artifactId,
      param: theme ?? (isDark ? "dark" : undefined),
    };
  }
  const initialSrc = getSandboxArtifactUrl(artifactId, initialThemeRef.current.param);

  const postThemeMessage = useCallback(() => {
    const win = iframeRef.current?.contentWindow;
    if (!win) return;
    try {
      win.postMessage(
        {
          source: "knowstar-host",
          type: "set-theme",
          theme: effectiveTheme,
        },
        "*",
      );
    } catch {
      // Ignore cross-origin postMessage errors during frame navigation
    }
  }, [effectiveTheme]);

  useEffect(() => {
    postThemeMessage();
  }, [postThemeMessage]);

  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      const frameWindow = iframeRef.current?.contentWindow;
      if (!frameWindow || event.source !== frameWindow || event.origin !== "null") {
        return;
      }

      const data = event.data;
      if (!isPlainObject(data)) {
        return;
      }

      if (
        data.source !== "knowstar-sandbox" ||
        data.type !== "runtime-error" ||
        data.artifactId !== artifactId
      ) {
        return;
      }

      const message = data.message;
      if (typeof message !== "string" || message.length === 0 || message.length > 512) {
        return;
      }

      const line = typeof data.line === "number" && Number.isFinite(data.line) ? data.line : null;
      const col = typeof data.col === "number" && Number.isFinite(data.col) ? data.col : null;
      const stack = typeof data.stack === "string" ? data.stack.slice(0, 2048) : null;

      onRuntimeErrorRef.current?.({
        artifactId,
        message,
        line,
        col,
        stack,
      });
    };

    window.addEventListener("message", handleMessage);
    return () => window.removeEventListener("message", handleMessage);
  }, [artifactId]);

  return (
    <iframe
      ref={iframeRef}
      data-testid="sandbox-frame"
      title={title}
      sandbox="allow-scripts"
      src={initialSrc}
      onLoad={postThemeMessage}
      className={cn(
        "ks-glass-surface h-full w-full rounded-xl border",
        className,
      )}
    />
  );
}
