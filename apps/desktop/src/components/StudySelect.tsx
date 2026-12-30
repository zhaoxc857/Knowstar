import type { ComponentProps } from "react";
import { Select, supportsPicker } from "./ui/form";
import { DocExcerpt } from "./DocExcerpt";
import { mayContainMath } from "./mathHint";

type Props = Omit<ComponentProps<typeof Select>, "children" | "size" | "multiple" | "value"> & {
  items: readonly { id: string; title: string }[];
  value: string;
  emptyLabel: string;
};

export function StudySelect({ items, value, emptyLabel, ...props }: Props) {
  const active = !supportsPicker && value ? items.find(item => item.id === value)?.title : null;
  return (
    <>
      <Select {...props} value={value}>
        <option value="">{emptyLabel}</option>
        {items.map(({ id, title }) => (
          <option key={id} value={id}>
            {supportsPicker && mayContainMath(title) ? <DocExcerpt text={title} /> : title}
          </option>
        ))}
      </Select>
      {active && mayContainMath(active) && (
        <span className="block min-w-0 max-w-full overflow-auto text-sm"><DocExcerpt text={active} /></span>
      )}
    </>
  );
}
