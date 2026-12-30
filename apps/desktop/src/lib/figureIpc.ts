import { invokeCommand as invoke } from "@/lib/ipc";
import type { QuickNoteRect } from "./quickNotesIpc";

export interface FigureCardInput {
  materialId: string;
  source: { page: number; sourceHash: string };
  crop: QuickNoteRect;
  masks: QuickNoteRect[];
  answers: string[];
  pngBase64: string;
}

export interface FigureReveal {
  attemptId: string;
  response: string;
  answer: string;
  outcome: "independent" | "assisted" | "ungraded";
}

export interface FigurePrompt {
  materialId: string;
  materialTitle: string;
  page: number;
  rep: number;
  mask: QuickNoteRect;
  pngBase64: string;
  hasAnswer: boolean;
  independentCount: number;
  previous: FigureReveal | null;
}

export interface PageLink {
  kind: "card" | "figure" | "mistake";
  id: string;
  page: number;
  end: number;
  title: string;
  detail: string;
}

export const figureApi = {
  save: (input: FigureCardInput) => invoke<string[]>("figure_cards_create", { input }),
  get: (cardId: string) => invoke<FigurePrompt>("figure_review_get", { cardId }),
  reveal: (cardId: string, rep: number, response: string, assisted: boolean) =>
    invoke<FigureReveal>("figure_review_reveal", { cardId, rep, response, assisted }),
  links: (materialId: string, sourceHash: string) =>
    invoke<PageLink[]>("material_page_links", { materialId, sourceHash }),
};
