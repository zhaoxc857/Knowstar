import { invokeCommand as invoke } from "@/lib/ipc";

export type QuickNoteSourceStatus = "available" | "missing" | "changed";
export type QuickNoteRefKind = "page" | "quote" | "image" | "tutor";

export interface QuickNoteRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface QuickNoteRef {
  /** A UUID generated once at insertion, also used in ks-note-ref: links. */
  id: string;
  kind: QuickNoteRefKind;
  sourceMaterialId?: string | null;
  sourceTitleSnapshot?: string | null;
  pageStart?: number | null;
  pageEnd?: number | null;
  quoteSnapshot?: string | null;
  conversationId?: string | null;
  messageId?: string | null;
  citationsJson?: string | null;
  rect?: QuickNoteRect | null;
  chunkId?: string | null;
  attachmentId?: string | null;
  /** Upload only. A PNG without the data URL prefix, never returned by get/save/list. */
  pngBase64?: string;
  sourceStatus?: QuickNoteSourceStatus;
}

interface QuickNoteMetadata {
  id: string;
  materialId: string;
  materialTitleSnapshot: string;
  courseId: string | null;
  courseTitle: string | null;
  sourceStatus: QuickNoteSourceStatus;
  title: string;
  revision: number;
  createdAt: number;
  updatedAt: number;
  deletedAt: number | null;
}

export interface QuickNote extends QuickNoteMetadata {
  bodyMarkdown: string;
  refs: QuickNoteRef[];
}

export interface QuickNoteSummary extends QuickNoteMetadata {
  excerpt: string;
}

export interface QuickNoteSaveInput {
  materialId: string;
  /** One editing session can produce several successful autosaves. */
  editId?: string;
  /** Zero creates a new note. A stale revision fails with error code "conflict". */
  expectedRevision: number;
  title: string;
  bodyMarkdown: string;
  /** Existing refs are immutable and retained when omitted, including during undo. */
  refs?: QuickNoteRef[];
}

export interface QuickNoteListInput {
  query?: string;
  materialId?: string;
  courseId?: string;
  deleted?: boolean;
  limit?: number;
  offset?: number;
}

export const quickNotesApi = {
  get: (materialId: string) =>
    invoke<QuickNote | null>("quick_note_get", { materialId }),
  save: (input: QuickNoteSaveInput) =>
    invoke<QuickNote>("quick_note_save", { input }),
  list: (input: QuickNoteListInput = {}) =>
    invoke<QuickNoteSummary[]>("quick_note_list", { input }),
  delete: (id: string, expectedRevision: number) =>
    invoke<QuickNote>("quick_note_delete", { id, expectedRevision }),
  restore: (id: string, expectedRevision: number) =>
    invoke<QuickNote>("quick_note_restore", { id, expectedRevision }),
  getAttachment: (noteId: string, attachmentId: string) =>
    invoke<string>("quick_note_get_attachment", { noteId, attachmentId }),
  /** The Rust command owns the native save dialog. Cancellation returns null. */
  export: (id: string) => invoke<string | null>("quick_note_export", { id }),
};
