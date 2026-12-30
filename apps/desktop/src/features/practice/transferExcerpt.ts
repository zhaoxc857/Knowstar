/** The generated challenge precedes the final self-check and its answer key. */
export function transferExcerpt(markdown: string): string {
  const card = /^(?:[ \t]*>)*[ \t]*(?::::question|(?:`{3,}|~{3,})[ \t]*ks-question)(?=\s|$)/im;
  const end = markdown.search(card);
  return markdown.slice(0, end < 0 ? 2400 : Math.min(end, 2400)).trim();
}
