import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useErrorText } from "@/lib/errors";
import type { ExportToolName } from "@/lib/exportToolsIpc";
import { api } from "@/lib/ipc";

interface ToolDownloadFailure {
  error: unknown;
  tools: ExportToolName[];
}

export function useExportTools() {
  const toolsQuery = useQuery({
    queryKey: ["exportTools"],
    queryFn: api.exportCheckTools,
    staleTime: 30_000,
  });
  const errorText = useErrorText();
  const [failure, setToolDownloadError] = useState<ToolDownloadFailure | null>(null);
  const recovered = failure?.tools.every((tool) => toolsQuery.data?.[`${tool}Available`]);

  useEffect(() => {
    if (recovered) setToolDownloadError(null);
  }, [recovered]);

  const toolDownloadError = failure && !recovered ? errorText(failure.error) : null;
  return { toolsQuery, toolDownloadError, setToolDownloadError };
}
