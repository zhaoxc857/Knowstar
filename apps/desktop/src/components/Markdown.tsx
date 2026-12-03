import { DocRenderer } from "@/components/DocRenderer";

export function Markdown({ children }: { children: string }) {
  return <DocRenderer content={children} autoResolveCitations={false} />;
}
