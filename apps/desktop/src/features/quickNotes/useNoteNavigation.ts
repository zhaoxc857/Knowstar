import { useLayoutEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router";
import { studyState, type StudyOrigin } from "@/components/learning/StudyNavigation";
import type { NoteSession } from "./noteSession";

// A write should finish even after switching notes, but only the last request
// from the still-open note may change the route.
export function useNoteNavigation(session: NoteSession) {
  const navigate = useNavigate();
  const location = useLocation();
  const request = useRef(0);
  useLayoutEffect(() => () => { request.current++; }, [session]);
  return async (path: string, origin: StudyOrigin = { kind: "note" }) => {
    const id = ++request.current;
    if (await session.flush() && id === request.current) void navigate(path, { state: studyState(location, origin) });
  };
}
