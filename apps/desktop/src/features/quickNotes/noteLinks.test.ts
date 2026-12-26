import { expect, it } from "vitest";
import { NoteLinks } from "./noteLinks";

it("keeps a page link, screenshot and two same-page excerpts distinct across edits and undo", () => {
  const links = new NoteLinks();
  const raw = ["[p4](ks-note-ref:a)", "![p4](ks-note-ref:b)", "[p4](ks-note-ref:c)", "[p4](ks-note-ref:d)"];
  const literal = "〔p4·1〕 [p4](https://example.org)";
  const text = links.compact(literal + "\n" + raw.join("\n"));
  const labels = text.split("\n").slice(1);
  expect(text).not.toContain("ks-note-ref:");
  expect(new Set(labels).size).toBe(4);
  expect(links.expand(text)).toBe(literal + "\n" + raw.join("\n"));
  expect(links.compact(raw[3])).toBe(labels[3]);
  expect(links.expand(labels[2] + labels[0])).toBe(raw[2] + raw[0]);
  expect(links.insertionPoint(labels[0], 2)).toBe(labels[0].length);
  expect(links.insertionPoint(labels[0], 0)).toBe(0);
  expect(new NoteLinks().expand(text)).toBe(text);
});
