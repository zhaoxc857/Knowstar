import { act, fireEvent, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { NotePreview } from "./NotePreview";
import { referenceMarkdown } from "./noteSources";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";

const button = (name: string) => screen.getByRole("button", { name });

it("renders handwritten indices and delimited fractions in recall mode", () => {
  const body = String.raw`电流 I_{OH\max}，比例 \(\frac{I_{OH}}{I_{IH}}\)，` + "`Q_A`";
  renderWithProviders(<NotePreview body={body} refs={[]} onJump={vi.fn()} />);
  const el = screen.getByTestId("quick-note-preview");
  expect(el.querySelectorAll("msub")).toHaveLength(3);
  expect(el.querySelector("mfrac")).not.toBeNull();
  expect(el.querySelector("code")).toHaveTextContent("Q_A");
  fireEvent.click(button("遮挡自测"));
  expect(el.querySelector(".katex")).toBeNull();
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(2);
});

it("lets readers recall bold text, highlighted phrases and complete formulas without changing the note", () => {
  const body = "定律 **欧姆定律** 使用 ==电阻== $I=V/R$。\n\n$$\nP=UI\n$$\n\n`**code** ==code==`";
  const view = renderWithProviders(<NotePreview body={body} refs={[]} onJump={vi.fn()} />);
  const preview = screen.getByTestId("quick-note-preview");
  expect(preview.querySelectorAll(".katex")).toHaveLength(2);
  expect(preview.querySelector("strong")).toHaveTextContent("欧姆定律");
  expect(preview.querySelector("mark")).toHaveTextContent("电阻");
  fireEvent.click(button("遮挡自测"));
  expect(button("遮挡自测")).toHaveAttribute("aria-pressed", "true");
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(4);
  expect(preview).not.toHaveTextContent(/欧姆定律|电阻|P=UI/);
  expect(preview.querySelector(".katex")).toBeNull();
  expect(preview.querySelector("code")).toHaveTextContent("**code** ==code==");
  const first = button("揭开第 1 处");
  first.focus();
  fireEvent.click(first);
  expect(first).toHaveFocus();
  expect(first).toHaveTextContent("欧姆定律");
  expect(first).toHaveAttribute("aria-expanded", "true");
  fireEvent.click(button("揭开第 4 处"));
  expect(preview.querySelectorAll(".katex")).toHaveLength(1);
  expect(preview.querySelector(".katex-display")).toBeInTheDocument();
  fireEvent.click(button("全部重新遮挡"));
  expect(preview.querySelector(".katex")).toBeNull();
  fireEvent.click(button("遮挡自测"));
  expect(preview.querySelectorAll(".katex")).toHaveLength(2);
  expect(preview.querySelector("strong")).toHaveTextContent("欧姆定律");
  view.rerender(<NotePreview body="普通笔记" refs={[]} onJump={vi.fn()} />);
  expect(screen.queryByRole("button")).toBeNull();
});

it("keeps source actions, literal excerpts, math inside bold text and code separate", () => {
  const ref: QuickNoteRef = { id: "ab", kind: "quote", pageStart: 4, quoteSnapshot: "==例子== **强调**" };
  const body = "**[来源](ks-note-ref:ab)** **能量 $E=mc^2$**" + referenceMarkdown(ref, "第 4 页") +
    "\n\n```md\n==example==\n```\n\n![remote](https://example.net/a.png) <script>dangerous()</script>";
  const jump = vi.fn();
  const { container } = renderWithProviders(<NotePreview body={body} refs={[ref]} onJump={jump} />);
  fireEvent.click(button("遮挡自测"));
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(1);
  expect(container.querySelector("blockquote")).toHaveTextContent("==例子== **强调**");
  expect(container.querySelector("pre")).toHaveTextContent("==example==");
  expect(container.querySelector("img, a, button button, script")).toBeNull();
  fireEvent.click(button("来源"));
  expect(jump).toHaveBeenCalledWith(ref);
  fireEvent.click(button("揭开第 1 处"));
  expect(container.querySelector("strong .katex")).toBeInTheDocument();
});

it("leaves comparisons and escaped markers alone while supporting formatted block quotes", () => {
  const body = "a == b == c\n\n\\=\\=literal\\=\\=\n\n> **bold** and ==a phrase==";
  renderWithProviders(<NotePreview body={body} refs={[]} onJump={vi.fn()} />);
  fireEvent.click(button("遮挡自测"));
  const preview = screen.getByTestId("quick-note-preview");
  expect(preview).toHaveTextContent("a == b == c");
  expect(preview).toHaveTextContent("==literal==");
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(2);
  expect(preview).not.toHaveTextContent(/bold|a phrase/);
});

it("switches to English and forgets the revealed answers when the note changes", async () => {
  await act(async () => { await i18n.changeLanguage("en-US"); });
  try {
    const view = renderWithProviders(<NotePreview body="**a**" refs={[]} onJump={vi.fn()} />);
    fireEvent.click(button("Recall"));
    fireEvent.click(button("Reveal area 1"));
    view.rerender(<NotePreview body="**b**" refs={[]} onJump={vi.fn()} />);
    expect(button("Recall")).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(button("Recall"));
    expect(button("Reveal area 1")).toHaveAttribute("aria-expanded", "false");
  } finally {
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
  }
});
