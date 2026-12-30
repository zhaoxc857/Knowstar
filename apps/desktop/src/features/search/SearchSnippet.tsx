import { StudyLabel } from "@/components/StudyLabel";
import { mayContainMath } from "@/components/mathHint";

export function SearchSnippet({ text, query }: { text: string; query: string }) {
  const index = text.toLowerCase().indexOf(query.toLowerCase());
  if (index < 0 || !query || mayContainMath(text)) return <StudyLabel text={text} />;
  return (
    <>
      {text.slice(0, index)}
      <mark className="rounded-sm bg-primary/15 text-primary-text">{text.slice(index, index + query.length)}</mark>
      {text.slice(index + query.length)}
    </>
  );
}
