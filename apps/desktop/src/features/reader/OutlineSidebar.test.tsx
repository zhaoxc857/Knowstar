import { fireEvent, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { renderWithProviders } from "@/test/testUtils";
import { OutlineSidebar } from "./OutlineSidebar";

it("keeps the full section label and its page jump when rendering subscripts and superscripts", () => {
  const section = { id: "a", materialId: "m", parentId: null, ord: 0, level: 1,
    title: "第1节 $x_i^2$，10^{-3}，V_{OH} ![图](https://example.org/1.png)", pageStart: 3, pageEnd: 4 };
  const select = vi.fn();
  renderWithProviders(<OutlineSidebar sections={[section]} currentPage={3} onSelectSection={select} />);
  const entry = screen.getByRole("button", { name: /第1节/ });
  expect(entry.querySelector("msubsup")).not.toBeNull();
  expect(entry.querySelector("msup")).not.toBeNull();
  expect(entry.querySelector("msub")).not.toBeNull();
  expect(entry.querySelector(".katex-error, img, a")).toBeNull();
  fireEvent.click(entry);
  expect(select).toHaveBeenCalledWith(section);
});
