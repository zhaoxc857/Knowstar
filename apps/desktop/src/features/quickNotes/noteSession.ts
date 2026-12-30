import { useEffect, useMemo } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { createStore } from "zustand/vanilla";
import { api } from "@/lib/ipc";
import { NoteLinks } from "./noteLinks";
import { quickNotesApi, type QuickNote, type QuickNoteRef, type QuickNoteSaveInput } from "@/lib/quickNotesIpc";

export interface NoteState {
  status: "initial" | "loading" | "loadError" | "idle" | "dirty" | "saving" | "saved" | "error" | "conflict";
  note: QuickNote | null;
  title: string;
  bodyMarkdown: string;
  pending: QuickNoteRef[];
  backups: QuickNoteSaveInput[];
  error?: unknown;
  recoveryFailed?: boolean;
  titleDraft?: boolean;
}

export const unsaved = ({ status }: NoteState) =>
  status === "dirty" || status === "saving" || status === "error" || status === "conflict";

const sessions = new Map<string, NoteSession>();
// Window fallback when disk storage is unavailable. Title-only drafts never
// enter the database or the body recovery/retry queue.
const draftTitles = new Map<string, string>();
type StoredDraft = QuickNoteSaveInput & { savedAt?: number; backup?: boolean; conflict?: boolean };
interface DraftSlot {
  key: string;
  raw: string;
  draft: StoredDraft;
}

// One queue for a material, shared when moving between the reader and My Notes.
export class NoteSession {
  readonly links = new NoteLinks();
  readonly materialId: string;
  readonly state = createStore<NoteState>(() => ({
    status: "initial", note: null, title: "", bodyMarkdown: "", pending: [], backups: [],
  }));
  private seq = 0;
  private loading?: Promise<void>;
  private saving?: Promise<boolean>;
  private debounce?: number;
  private deadline?: number;
  private recoveryKey = "";
  private slot?: DraftSlot;
  private baseRevision = 0;
  private initialTitle = "";
  private storedTitle: string | null = null;
  private editId?: string;
  private lastEdit = 0;
  users = 0;

  constructor(materialId: string) {
    this.materialId = materialId;
  }

  load(defaultTitle: string) {
    if (this.loading) return this.loading;
    if (!["initial", "loadError"].includes(this.state.getState().status)) return Promise.resolve();
    this.initialTitle = defaultTitle.slice(0, 200);
    this.state.setState({ status: "loading" });
    this.loading = this.read().finally(() => { this.loading = undefined; });
    return this.loading;
  }

  private async read() {
    try {
      const [note, info] = await Promise.all([quickNotesApi.get(this.materialId), api.appInfo().catch(() => null)]);
      if (note && note.materialId !== this.materialId) throw new Error();
      this.recoveryKey = info?.dataDir ? `knowstar.quickNote:${info.dataDir}:${this.materialId}` : "";
      if (this.recoveryKey) {
        try { this.storedTitle = localStorage.getItem(this.recoveryKey + ":title"); }
        catch { /* The in-memory fallback remains available. */ }
      }
      const drafts = this.readDrafts().filter(({ draft }) =>
        draft.backup || draft.bodyMarkdown !== note?.bodyMarkdown || draft.title.trim() !== note?.title);
      this.slot = drafts.find(({ draft }) => !draft.backup);
      const others = drafts.filter(entry => entry !== this.slot).map(entry => entry.draft);
      this.accept(note, others);
      const recovered = this.slot?.draft;
      if (recovered) {
        // The current database version isn't the version this draft was written against.
        this.baseRevision = recovered.expectedRevision;
        this.state.setState({
          title: recovered.title, titleDraft: false, bodyMarkdown: recovered.bodyMarkdown, pending: recovered.refs ?? [],
          status: note?.deletedAt || recovered.conflict || others.some(item => !item.backup) ||
            recovered.expectedRevision !== (note?.revision ?? 0) ? "conflict" : "error",
        });
      }
    } catch (error) {
      this.state.setState({ status: "loadError", error });
    }
  }

  private readDrafts(): DraftSlot[] {
    const slots: DraftSlot[] = [];
    if (!this.recoveryKey) return slots;
    try {
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i);
        // Also read the original single-slot draft and backup keys.
        if (!key || (key !== this.recoveryKey && key !== this.recoveryKey + ":backup" &&
            !key.startsWith(this.recoveryKey + ":draft:"))) continue;
        const raw = localStorage.getItem(key);
        if (!raw) continue;
        let draft: StoredDraft;
        try { draft = JSON.parse(raw); } catch { continue; }
        if (draft?.materialId !== this.materialId || typeof draft.title !== "string" ||
            typeof draft.bodyMarkdown !== "string" || !Array.isArray(draft.refs) ||
            !Number.isSafeInteger(draft.expectedRevision) || draft.expectedRevision < 0) continue;
        if (key === this.recoveryKey + ":backup") draft.backup = true;
        slots.push({ key, raw, draft });
      }
    } catch { /* Recovery storage may be disabled. */ }
    return slots.sort((a, b) => (b.draft.savedAt ?? 0) - (a.draft.savedAt ?? 0));
  }

  private accept(note: QuickNote | null, backups = this.state.getState().backups) {
    this.baseRevision = note?.revision ?? 0;
    if (note) this.persistTitle(null);
    const title = draftTitles.get(this.recoveryKey) ?? this.storedTitle;
    const titleDraft = !note && !!title?.trim() && title.length <= 200;
    this.state.setState({
      note, title: note?.title ?? (titleDraft ? title! : this.initialTitle), titleDraft, bodyMarkdown: note?.bodyMarkdown ?? "",
      pending: [], status: note ? "saved" : "idle", error: undefined,
      recoveryFailed: titleDraft && title !== this.storedTitle, backups,
    });
  }

  private persistTitle(title: string | null) {
    if (!this.recoveryKey) return false;
    const key = this.recoveryKey + ":title";
    if (title) draftTitles.set(this.recoveryKey, title);
    else draftTitles.delete(this.recoveryKey);
    try {
      // Saving a body or discarding an old title must not clear another window's edits.
      if (localStorage.getItem(key) !== this.storedTitle) return false;
      if (title) localStorage.setItem(key, title);
      else if (this.storedTitle !== null) localStorage.removeItem(key);
      this.storedTitle = title;
      draftTitles.delete(this.recoveryKey);
      return true;
    } catch { return false; }
  }

  discardTitle() {
    if (this.state.getState().status === "idle") this.edit({ title: this.initialTitle });
  }

  private snapshot(): QuickNoteSaveInput {
    const { title, bodyMarkdown, pending } = this.state.getState();
    return { materialId: this.materialId, expectedRevision: this.baseRevision, title, bodyMarkdown, refs: pending };
  }

  private persist(input?: QuickNoteSaveInput, backup = false, conflict = this.state.getState().status === "conflict") {
    if (!this.recoveryKey) return false;
    try {
      // Two windows can recover the same draft. Fork if the other window changed it.
      if (this.slot && localStorage.getItem(this.slot.key) !== this.slot.raw) this.slot = undefined;
      if (input) {
        const key = this.slot?.key ?? this.recoveryKey + ":draft:" + crypto.randomUUID();
        const draft = { ...input, savedAt: Date.now(), backup, conflict };
        const raw = JSON.stringify(draft);
        localStorage.setItem(key, raw);
        this.slot = backup ? undefined : { key, raw, draft };
      } else if (this.slot) {
        localStorage.removeItem(this.slot.key);
        this.slot = undefined;
      }
      return true;
    } catch { return false; }
  }

  async loadLatest() {
    if (this.state.getState().status !== "conflict") return;
    try {
      const note = await quickNotesApi.get(this.materialId);
      if (note && note.materialId !== this.materialId) throw new Error();
      const { status, backups } = this.state.getState();
      if (status !== "conflict") return;
      const backup = this.snapshot();
      if (!this.persist(backup, true)) {
        this.state.setState({ recoveryFailed: true });
        return;
      }
      this.accept(note, [backup, ...backups]);
    } catch (error) { this.state.setState({ error }); }
  }

  async refreshAfterAgent() {
    if (this.loading) await this.loading;
    const previous = this.state.getState();
    if (previous.status !== "saved" && previous.status !== "idle") return;
    try {
      const note = await quickNotesApi.get(this.materialId);
      // A user can start typing while IPC is in flight. Even a successful save
      // changes the state identity, so an older response cannot roll it back.
      if (this.state.getState() !== previous || (note && note.materialId !== this.materialId)) return;
      this.accept(note);
    } catch (error) {
      if (this.state.getState() === previous) this.state.setState({ status: "loadError", error });
    }
  }

  async setDeleted(deleted: boolean) {
    if (!await this.flush()) return false;
    const note = this.state.getState().note;
    if (!note) return false;
    const seq = this.seq;
    const result = await (deleted ? quickNotesApi.delete : quickNotesApi.restore)(note.id, note.revision);
    if (this.seq !== seq) {
      this.state.setState({ status: "conflict", recoveryFailed: !this.persist(this.snapshot(), false, true) });
      return false;
    }
    this.accept(result);
    return true;
  }

  edit(change: Partial<Pick<NoteState, "title" | "bodyMarkdown">>, ref?: QuickNoteRef) {
    const prev = this.state.getState();
    if (prev.note?.deletedAt || ["initial", "loading", "loadError"].includes(prev.status)) return;
    const pending = ref ? [...prev.pending, ref] : [...prev.pending];
    // Copying a recovered excerpt back into this note must also recover its unsaved source or crop.
    if (prev.backups.length && change.bodyMarkdown?.includes("(ks-note-ref:")) {
      const linked = new Set(Array.from(change.bodyMarkdown.matchAll(/\(ks-note-ref:([^)]+)\)/g), match => match[1]));
      for (const item of [...prev.note?.refs ?? [], ...pending]) linked.delete(item.id);
      for (const backup of prev.backups) {
        for (const item of backup.refs ?? []) {
          if (item && linked.delete(item.id)) pending.push(item);
        }
      }
    }
    const empty = !prev.note && !(change.bodyMarkdown ?? prev.bodyMarkdown).trim() && !pending.length && !this.saving;
    const now = Date.now();
    if (!this.editId || now < this.lastEdit || now - this.lastEdit >= 300_000) {
      this.editId = crypto.randomUUID();
    }
    this.lastEdit = now;
    this.seq++;
    const status = prev.status === "conflict" ? "conflict" : empty ? "idle" : "dirty";
    this.state.setState({ ...change, pending, status, titleDraft: false });
    window.clearTimeout(this.debounce);
    if (status === "idle") {
      const title = change.title ?? prev.title;
      const titleDraft = !!title.trim() && title !== this.initialTitle;
      const stored = this.persistTitle(titleDraft ? title : null);
      this.state.setState({ titleDraft, recoveryFailed: !stored });
      this.persist();
    }
    if (status === "conflict") this.state.setState({ recoveryFailed: !this.persist(this.snapshot()) });
    if (status !== "dirty") return;
    this.debounce = window.setTimeout(() => void this.flush(), 500);
    this.deadline ??= window.setTimeout(() => void this.flush(), 3000);
  }

  private clearTimers() {
    window.clearTimeout(this.debounce);
    window.clearTimeout(this.deadline);
    this.deadline = undefined;
  }

  flush(): Promise<boolean> {
    this.clearTimers();
    // A selection can start a cold load right before navigation or close.
    if (this.loading) return this.loading.then(() => this.flush());
    if (this.saving) return this.saving;
    const current = this.state.getState();
    if (!unsaved(current)) return Promise.resolve(true);
    if (current.status === "conflict") {
      this.state.setState({ recoveryFailed: !this.persist(this.snapshot()) });
      return Promise.resolve(false);
    }
    this.saving = this.drain().finally(() => { this.saving = undefined; });
    return this.saving;
  }

  private async drain() {
    while (unsaved(this.state.getState())) {
      this.clearTimers();
      const seq = this.seq;
      const input = this.snapshot();
      this.persist(input);
      this.state.setState({ status: "saving", error: undefined });
      try {
        if (!input.title.trim() || input.title.length > 200 || input.bodyMarkdown.length > 1_000_000) {
          throw new RangeError();
        }
        const note = await quickNotesApi.save({ ...input, title: input.title.trim(), editId: this.editId });
        if (note.materialId !== this.materialId || note.revision <= input.expectedRevision) throw new Error();
        // A response only acknowledges what was sent. Subsequent insertions keep their own assets.
        const pending = this.state.getState().pending.slice(input.refs?.length ?? 0);
        this.baseRevision = note.revision;
        this.persistTitle(null);
        this.state.setState({ note, pending, status: this.seq === seq ? "saved" : "dirty", recoveryFailed: false });
        if (this.seq === seq) this.persist();
      } catch (error) {
        const conflict = error !== null && typeof error === "object" && "code" in error && error.code === "conflict";
        this.clearTimers();
        this.state.setState({ status: conflict ? "conflict" : "error", error, recoveryFailed: !this.persist(this.snapshot(), false, conflict) });
        return false;
      }
    }
    return true;
  }
}

export function useNoteSession(materialId: string) {
  const client = useQueryClient();
  const session = useMemo(() => sessions.get(materialId) ?? new NoteSession(materialId), [materialId]);
  useEffect(() => {
    sessions.set(materialId, session);
    session.users++;
    return () => {
      session.users--;
      const before = session.state.getState().note;
      void session.flush().then(ok => {
        if (session.state.getState().note !== before) void client.invalidateQueries({ queryKey: ["quick-notes"] });
        if (ok && !session.users && sessions.get(materialId) === session) sessions.delete(materialId);
      });
    };
  }, [client, materialId, session]);
  return session;
}

export async function flushNotes() {
  const results = await Promise.all(Array.from(sessions.values(), session => session.flush()));
  return results.every(Boolean);
}

export function firstUnsavedMaterial() {
  return [...sessions.values()].find(session => unsaved(session.state.getState()))?.materialId;
}

export function noteDirty(materialId?: string | null): boolean {
  const state = materialId && sessions.get(materialId)?.state.getState();
  return !!state && (unsaved(state) || state.status === "loading" || state.status === "loadError");
}

export function refreshAgentNote(materialId: string) {
  return sessions.get(materialId)?.refreshAfterAgent();
}
