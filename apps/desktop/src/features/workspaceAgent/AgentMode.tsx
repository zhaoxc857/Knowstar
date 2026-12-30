import { useTranslation } from "react-i18next";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useAgentRuns } from "./agentQueries";

export function AgentMode({ active, onChange }: { active: boolean; onChange: (agent: boolean) => void }) {
  const { t } = useTranslation();
  return (
    <div className="ks-segments shrink-0 text-xs" role="group" aria-label={t("workspaceAgent.mode")}>
      <button type="button" data-testid="agent-qa" aria-pressed={!active} onClick={() => onChange(false)}>
        {t("workspaceAgent.qa")}
      </button>
      <button type="button" data-testid="agent-mode" aria-pressed={active} onClick={() => onChange(true)}>
        Agent
      </button>
    </div>
  );
}

export function AgentHistory({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation();
  const { runs } = useAgentRuns(sessionId);
  if (!runs.length) return null;
  return (
    <details className="mx-4 max-h-[24%] shrink-0 overflow-auto rounded-lg bg-muted/50 px-3 py-1.5 text-xs">
      <summary className="cursor-pointer text-muted-foreground">
        {t("workspaceAgent.records", { count: runs.length })}
      </summary>
      {runs.map(run => (
        <div key={run.taskId} className="mt-2 border-t py-2 [overflow-wrap:anywhere]">
          <b><DocExcerpt text={run.userText} /></b>
          <p>{t("workspaceAgent.phase." + run.phase)} · <DocExcerpt text={run.message} /></p>
          {run.changes.map((item, index) => <p key={index}>{item.day} <DocExcerpt text={item.after} /></p>)}
          {run.receiptId && <p>{t("workspaceAgent.receipt")} {run.receiptId}</p>}
          {run.undoReceiptId && <p>{t("workspaceAgent.undoReceipt")} {run.undoReceiptId}</p>}
        </div>
      ))}
    </details>
  );
}
