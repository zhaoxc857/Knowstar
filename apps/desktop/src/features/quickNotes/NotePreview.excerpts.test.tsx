import { fireEvent, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import { renderWithProviders } from "@/test/testUtils";
import { NotePreview } from "./NotePreview";
import { referenceMarkdown } from "./noteSources";

it.each(["quote", "tutor"] as const)("keeps a %s excerpt literal alongside handwritten and list math", kind => {
  const excerpt = "[例](https://example.com) **字**\nI_OH x² \\(x+1\\) $y$ ==literal==";
  const ref: QuickNoteRef = { id: "abc", kind, quoteSnapshot: excerpt, pageStart: 3 };
  const body = "正文 \\(\\frac{1}{2}\\)" + referenceMarkdown(ref, "来源") +
    "- 第一项 I_OH\n- 第二项 $x$\n\n> 普通引用 x²";
  const { container } = renderWithProviders(<NotePreview body={body} refs={[ref]} onJump={vi.fn()} />);
  const [source, ordinary] = container.querySelectorAll("blockquote");
  expect(source).toHaveTextContent(excerpt.replace("\n", " "));
  expect(source.querySelector(".katex, a, img, mark")).toBeNull();
  expect(container.querySelector("mfrac")).not.toBeNull();
  expect(container.querySelectorAll("li .katex")).toHaveLength(2);
  expect(ordinary.querySelector(".katex")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "遮挡自测" }));
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(4);
  expect(source).toHaveTextContent(excerpt.replace("\n", " "));
});
