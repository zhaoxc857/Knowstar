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
type LocalAttempt = {
  card: GuideCardState | null;
  pending: boolean;
  error: unknown;
  base: GuideCardState | undefined;
};

export function useReviewAttempt({questionId, artifactId, cardKey, state}: Context) {
  const qc = useQueryClient();
  const key = JSON.stringify([questionId, artifactId, cardKey]);
  const active = useRef(key);
  active.current = key;
  // A learner can leave this question and submit another before the first reply arrives.
  const [attempts, setAttempts] = useState<Record<string, LocalAttempt>>({});
  const requests = useRef(new Map<string, {
    action: string; req: ReviewAttemptEventReq; pending: boolean;
  }>());
  const current = attempts[key];
  function setLocal(value: LocalAttempt) {
    setAttempts(prev => ({ ...prev, [key]: value }));
  }
  const remote = state?.questionId === questionId ? state : null;
  const card = current?.card && (current.base === state || !remote || current.pending)
    ? current.card : remote;

  function restart() {
    if (!card || card.status !== "graded" || requests.current.get(key)?.pending) return;
    requests.current.delete(key);
    setLocal({ base:state,pending:false,error:null, card:{
      questionId,cardKey:cardKey ?? questionId,status:"new",assisted:false,
      sessionId:null,attemptId:null,score:null,source:null,feedback:null,answerJson:null,rubric:null,answerKey:null
    }});
  }

  async function send(kind:Action,payload:Payload={}):Promise<GuideCardState>{
    const previous = requests.current.get(key);
    if (previous?.pending || active.current !== key) throw new Error("review_request_conflict");
    const action = JSON.stringify([kind,payload]);
    const req:ReviewAttemptEventReq = previous?.action === action
      ? previous.req : {questionId,artifactId,cardKey,kind,...payload,
        sessionId:card?.sessionId ?? crypto.randomUUID(),eventId:crypto.randomUUID()};
    requests.current.set(key, {action,req,pending:true});
    setLocal({card,base:state,pending:true,error:null});
    try {
      const next = await api.reviewAttemptEvent(req);
      if (next.questionId !== questionId || next.sessionId !== req.sessionId) throw new Error("review_request_conflict");
      await Promise.all([
        invalidateAfterPracticeAttempt(qc, questionId),
        qc.invalidateQueries({ queryKey: ["question", questionId] }),
      ]);
      requests.current.delete(key);
      setLocal({base:state,card:next,pending:false,error:null});
      return next;
    } catch(error){
      requests.current.set(key, {action,req,pending:false});
      setLocal({base:state,card,pending:false,error});
      void qc.invalidateQueries({queryKey:["reviewGuideState"]});
      throw error;
    }
  }
  return {card,send,restart,pending:Boolean(current?.pending),error:current?.error ?? null};
}
