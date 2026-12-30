import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { normalizeAnnotationColor } from "@/lib/materialAnnotationsIpc";
import type { MaterialAnnotation } from "@/lib/materialAnnotationsIpc";
import { AnnotationsSidebar } from "./AnnotationsSidebar";

function annotation(id: string, overrides: Partial<MaterialAnnotation> = {}): MaterialAnnotation {
  return {
    id,
    materialId: "pdf",
    page: 4,
    kind: "highlight",
    color: "sky",
    quoteText: "",
    noteText: "",
    rectsJson: null,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  };
}

function markup(tool: string, noteText = "") {
  const points = tool === "text" ? [[0.2, 0.4]] : [[0.2, 0.4], [0.6, 0.7]];
  return annotation(tool, {
    kind: tool === "text" ? "note" : "highlight",
    noteText,
    rectsJson: JSON.stringify({ v: 1, tool, width: 2, points }),
  });
}

function setup(annotations: MaterialAnnotation[]) {
  const props = {
    materialId: "pdf",
    currentPage: 4,
    annotations,
    isLoading: false,
    onJumpToPage: vi.fn(),
    onCreateAnnotation: vi.fn(),
    onUpdateAnnotation: vi.fn().mockResolvedValue(undefined),
    onDeleteAnnotation: vi.fn().mockResolvedValue(undefined),
    onToggleBookmark: vi.fn(),
    onTurnIntoFlashcard: vi.fn(),
    onSendToTutor: vi.fn(),
  };
  const { rerender } = render(<AnnotationsSidebar {...props} />);
  return { props, rerender };
}

const drawingTools = ["pen", "marker", "line", "arrow", "rect", "ellipse"];
const highlight = annotation("selection", {
  quoteText: "Selected text",
  rectsJson: "[[0.1,0.2,0.4,0.6]]",
  color: "rose",
});

describe("AnnotationsSidebar page markup", () => {
  it("keeps only valid custom RGB colors and supports finding and changing a saved color", async () => {
    expect(normalizeAnnotationColor(" #AA42eB ")).toBe("#aa42eb");
    for (const raw of ["#ad1", "#12345600", "url(x)", "#12zabc"]) {
      expect(normalizeAnnotationColor(raw)).toBe("amber");
    }
    const { props } = setup([{ ...markup("pen"), color: "#aa42eb" }, highlight]);
    fireEvent.click(screen.getByTestId("annotations-color-filter-#aa42eb"));
    expect(screen.queryByTestId("annotation-card-selection")).toBeNull();
    fireEvent.click(screen.getByTestId("annotation-edit-pen"));
    const picker = screen.getByTestId("annotation-edit-color-custom");
    expect(picker).toHaveValue("#aa42eb");
    fireEvent.change(picker, { target: { value: "#335577" } });
    fireEvent.click(screen.getByTestId("annotation-edit-save-pen"));
    await waitFor(() => expect(props.onUpdateAnnotation).toHaveBeenCalledWith({
      id: "pen", color: "#335577", noteText: "",
    }));
  });

  it("distinguishes drawings from text notes, selections and bookmarks", () => {
    setup([
      ...drawingTools.map((tool) => markup(tool)),
      markup("text", "A page label"),
      highlight,
      annotation("note", { kind: "note", noteText: "A regular note" }),
      annotation("bookmark", { kind: "bookmark" }),
    ]);
    fireEvent.click(screen.getByTestId("annotations-filter-drawings"));
    expect(screen.getAllByTestId(/^annotation-card-/)).toHaveLength(drawingTools.length);
    for (const tool of drawingTools) {
      const card = within(screen.getByTestId(`annotation-card-${tool}`));
      expect(card.getByText(i18n.t(`reader.markup.${tool}`))).toBeInTheDocument();
      expect(card.queryByTestId(`annotation-flashcard-${tool}`)).toBeNull();
      expect(card.queryByTestId(`annotation-tutor-${tool}`)).toBeNull();
    }
    fireEvent.click(screen.getByTestId("annotations-filter-highlight"));
    expect(screen.getAllByTestId(/^annotation-card-/)).toHaveLength(1);
    expect(screen.getByText("Selected text")).toBeInTheDocument();
    expect(screen.getByTestId("annotation-flashcard-selection")).toBeEnabled();
    fireEvent.click(screen.getByTestId("annotations-filter-note"));
    expect(screen.getByText("A regular note")).toBeInTheDocument();
    expect(screen.getByText("A page label")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("annotations-filter-bookmark"));
    expect(screen.getByTestId("annotation-card-bookmark")).toBeInTheDocument();
    expect(screen.queryByTestId("annotation-edit-bookmark")).toBeNull();
  });

  it("combines tool name search with colors and reveals a clicked drawing on the page", () => {
    const items = [markup("pen"), markup("arrow"), highlight];
    const { rerender, props } = setup(items);
    fireEvent.change(screen.getByTestId("annotations-search-input"), {
      target: { value: i18n.t("reader.markup.arrow") },
    });
    expect(screen.getByTestId("annotation-card-arrow")).toBeInTheDocument();
    expect(screen.queryByTestId("annotation-card-pen")).toBeNull();
    fireEvent.click(screen.getByTestId("annotations-color-filter-rose"));
    expect(screen.getByTestId("annotations-empty")).toBeInTheDocument();
    rerender(<AnnotationsSidebar {...props} focusedAnnotationId="pen" />);
    expect(screen.getByTestId("annotation-card-pen")).toBeInTheDocument();
    expect(screen.getByTestId("annotations-color-filter-all")).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("annotations-search-input")).toHaveValue("");
  });

  it("jumps to a drawing, edits only its color and note, and deletes it", async () => {
    const { props } = setup([markup("rect")]);
    fireEvent.click(screen.getByTestId("annotation-jump-rect"));
    expect(props.onJumpToPage).toHaveBeenCalledWith(4);
    fireEvent.click(screen.getByTestId("annotation-edit-rect"));
    expect(screen.getByTestId("annotation-edit-color-sky")).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("annotation-edit-save-rect")).toBeEnabled();
    fireEvent.click(screen.getByTestId("annotation-edit-color-emerald"));
    fireEvent.change(screen.getByTestId("annotation-edit-input-rect"), {
      target: { value: " Check this " },
    });
    fireEvent.click(screen.getByTestId("annotation-edit-save-rect"));
    expect(props.onUpdateAnnotation).toHaveBeenCalledWith({
      id: "rect", color: "emerald", noteText: "Check this",
    });
    await waitFor(() => expect(screen.queryByTestId("annotation-edit-form-rect")).toBeNull());
    fireEvent.click(screen.getByTestId("annotation-delete-rect"));
    expect(props.onDeleteAnnotation).toHaveBeenCalledWith("rect");
  });

  it("typesets the quote and editable note without altering the saved math", async () => {
    const noteText = String.raw`输出 \overline{Q_{1}}，$Q_3^{n+1}$`;
    const { props } = setup([{ ...highlight, noteText, quoteText: String.raw`比值 $\frac{U_1}{U_2}$` }]);
    const card = screen.getByTestId("annotation-card-selection");
    expect(card.querySelector("blockquote mfrac")).toBeTruthy();
    expect(card.querySelector("mover msub")).toBeTruthy();
    expect(card.querySelector("msubsup")).toBeTruthy();
    fireEvent.click(screen.getByTestId("annotation-edit-selection"));
    expect(screen.getByTestId("annotation-edit-input-selection")).toHaveValue(noteText);
    expect(screen.getByTestId("annotation-edit-form-selection").querySelector("msubsup")).toBeTruthy();
    const updated = noteText + "，$X^{10}$";
    fireEvent.change(screen.getByTestId("annotation-edit-input-selection"), { target: { value: updated } });
    await waitFor(() => expect(screen.getByTestId("annotation-edit-form-selection").querySelector("msup")).toBeTruthy());
    fireEvent.click(screen.getByTestId("annotation-edit-save-selection"));
    await waitFor(() => expect(props.onUpdateAnnotation).toHaveBeenCalledWith(expect.objectContaining({ noteText: updated })));
  });

  it("requires visible text for a text box and enables study actions for meaningful notes", () => {
    const text = markup("text", "A term");
    const line = markup("line", "Compare the slopes");
    const { props } = setup([text, line]);
    fireEvent.click(screen.getByTestId("annotation-flashcard-text"));
    expect(props.onTurnIntoFlashcard).toHaveBeenCalledWith(text);
    fireEvent.click(screen.getByTestId("annotation-tutor-line"));
    expect(props.onSendToTutor).toHaveBeenCalledWith(line);
    fireEvent.click(screen.getByTestId("annotation-edit-text"));
    fireEvent.change(screen.getByTestId("annotation-edit-input-text"), { target: { value: "  " } });
    expect(screen.getByTestId("annotation-edit-save-text")).toBeDisabled();
  });
});
