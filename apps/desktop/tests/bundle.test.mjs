import assert from "node:assert/strict";
import { test } from "node:test";
import { build } from "vite";

// Check the emitted graph. A manual vendor group can pull an otherwise lazy
// renderer into every window simply by including a shared React dependency.
const { output } = await build({
  logLevel: "error",
  build: { write: false, minify: true, reportCompressedSize: false },
});
const files = new Map(output.map(file => [file.fileName, file]));
const chunks = output.filter(file => file.type === "chunk");

function staticDependencies(...modules) {
  const result = new Set();
  function visit(chunk) {
    if (result.has(chunk)) return;
    result.add(chunk);
    for (const name of chunk.imports) visit(files.get(name));
  }
  for (const path of modules) {
    const entry = chunks.find(chunk => chunk.moduleIds.some(id => id.endsWith(path)));
    assert.ok(entry, `Missing module ${path}`);
    visit(entry);
  }
  return [...result];
}

function hasMathStyles(dependencies) {
  return dependencies.some(chunk => [...chunk.viteMetadata.importedCss].some(name =>
    String(files.get(name).source).includes("KaTeX_Main"),
  ));
}

for (const [name, entry] of [
  ["home", "/src/app/router.tsx"],
  ["timer", "/src/features/pomodoro/PomodoroMini.tsx"],
]) {
  test(`${name} starts without a document renderer, PDF or editor`, () => {
    const deps = staticDependencies("/src/main.tsx", entry);
    const heavy = deps.flatMap(chunk => chunk.moduleIds).filter(id =>
      /\/node_modules\/(katex|react-markdown|pdfjs-dist|@codemirror)\//.test(id),
    );
    assert.deepEqual(heavy, []);
    assert.equal(hasMathStyles(deps), false);
  });
}

test("every math surface loads the local KaTeX styles", () => {
  for (const entry of [
    "/src/components/DocRenderer.tsx",
    "/src/features/reader/TextReader.tsx",
    "/src/features/quickNotes/NotePreview.tsx",
    "/src/features/quickNotes/LiveNoteEditor.tsx",
  ]) {
    assert.ok(hasMathStyles(staticDependencies(entry)), entry);
  }
});

test("no application chunk exceeds the default Vite warning limit", () => {
  const oversized = chunks.filter(chunk => Buffer.byteLength(chunk.code) > 500_000);
  assert.deepEqual(oversized.map(chunk => chunk.fileName), []);
});
