import {useRef, useState} from "react";
import {useQueryClient} from "@tanstack/react-query";
import {api} from "@/lib/ipc";
import type {GuideCardState, ReviewAttemptEventReq} from "@/lib/reviewIpc";
import {invalidateAfterPracticeAttempt} from "@/lib/learningCacheSync";

type Context = {
  questionId: string;
  artifactId: string | null;
  cardKey: string | null;
  state?: GuideCardState;
};
type Action = ReviewAttemptEventReq["kind"];
type Payload = Pick<ReviewAttemptEventReq,"answerJson"|"score">;

export function useReviewAttempt({questionId, artifactId, cardKey, state}: Context) {
  const qc = useQueryClient();
  const key = JSON.stringify([questionId, artifactId, cardKey]);
  const active = useRef(key);
  active.current = key;
  const [local, setLocal] = useState<{
    key: string; card: GuideCardState | null; pending: boolean; error: unknown;
    base: GuideCardState | undefined;
  }>();
  const retry = useRef<{key:string; action:string; req:ReviewAttemptEventReq} | null>(null);
  const inFlight = useRef<string | null>(null);
  const current = local?.key === key ? local : null;
  const remote = state?.questionId === questionId ? state : null;
  const card = current?.card && (current.base === state || !remote || current.pending)
    ? current.card : remote;

  function restart() {
    if (!card || card.status !== "graded" || inFlight.current === key) return;
    retry.current = null;
    setLocal({ key,base:state,pending:false,error:null, card:{
      questionId,cardKey:cardKey ?? questionId,status:"new",assisted:false,
      sessionId:null,attemptId:null,score:null,source:null,feedback:null,answerJson:null,rubric:null,answerKey:null
    }});
  }

  async function send(kind:Action,payload:Payload={}):Promise<GuideCardState>{
    if (inFlight.current === key || active.current !== key) throw new Error("review_request_conflict");
    const action = JSON.stringify([kind,payload]);
    const previous = retry.current;
    const req:ReviewAttemptEventReq = previous?.key === key && previous.action === action
      ? previous.req : {questionId,artifactId,cardKey,kind,...payload,
        sessionId:card?.sessionId ?? crypto.randomUUID(),eventId:crypto.randomUUID()};
    inFlight.current = key;
    retry.current = {key,action,req};
    setLocal({key,card,base:state,pending:true,error:null});
    try {
      const next = await api.reviewAttemptEvent(req);
      if (next.questionId !== questionId || next.sessionId !== req.sessionId) throw new Error("review_request_conflict");
      await Promise.all([
        invalidateAfterPracticeAttempt(qc, questionId),
        qc.invalidateQueries({ queryKey: ["question", questionId] }),
      ]);
      if (active.current === key && retry.current?.req === req) {
        retry.current = null;
        setLocal({key,base:state,card:next,pending:false,error:null});
      }
      return next;
    } catch(error){
      if(active.current===key) {
        setLocal({key,base:state,card,pending:false,error});
        void qc.invalidateQueries({queryKey:["reviewGuideState"]});
      }
      throw error;
    } finally {
      if(inFlight.current===key) inFlight.current = null;
    }
  }
  return {card,send,restart,pending:Boolean(current?.pending),error:current?.error ?? null};
}
