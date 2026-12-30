import { Link } from "react-router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { DocExcerpt } from "@/components/DocExcerpt";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { workspaceAgent } from "@/lib/workspaceAgentIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export function AgentGuides({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation();
  const explain = useErrorText();
  const qc = useQueryClient();
  const queryKey = ["workspaceAgentGuides", sessionId];
  const guides = useQuery({
    queryKey, queryFn: () => workspaceAgent.guides(sessionId), retry: false,
    refetchInterval: q => q.state.data?.some(g => ["queued","running"].includes(g.status)) ? 2500 : false,
  });
  const pause = useMutation({
    mutationFn: (id: string) => workspaceAgent.pauseGuide(sessionId,id),
    onSettled: () => qc.invalidateQueries({queryKey}),
  });
  return <>
    {guides.data?.map(task => <Card className="space-y-2 p-3 text-sm" variant="flat" key={task.id}>
      <p className="font-medium"><DocExcerpt text={task.title} /></p>
      <p className="text-xs tabular-nums text-muted-foreground">
        {t("tasks.status."+task.status)} · {task.completedSteps} / {task.totalSteps}
      </p>
      {task.errorCode && <p className="text-xs text-muted-foreground">{explain({code:task.errorCode,message:""})}</p>}
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="outline" onClick={() => useTaskDrawerStore.getState().openDrawer(task.id)}>
          {t("tasks.sidebarButton")}
        </Button>
        {task.kind === "review_v1" && task.status === "running" &&
          <Button size="sm" variant="outline" disabled={pause.isPending} onClick={() => pause.mutate(task.id)}>
            {t("workspaceControl.pause")}
          </Button>}
        {task.artifactId && <Link className={buttonVariants({size:"sm"})} to={"/artifacts/"+encodeURIComponent(task.artifactId)}>
          {t("tasks.actions.openArtifact")}
        </Link>}
      </div>
    </Card>)}
    {pause.error && <p role="alert">{explain(pause.error)}</p>}
  </>;
}
