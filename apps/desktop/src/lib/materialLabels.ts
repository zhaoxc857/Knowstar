import type { Material } from "@/lib/ipc";

/** Keep duplicate numbers consistent between the list and its selectors, even after sorting or editing. */
export function duplicateMaterialNumbers(materials: readonly Material[]) {
  const groups = new Map<string, Material[]>();
  for (const material of materials) {
    const key = material.title.trim().normalize().toLowerCase();
    const group = groups.get(key);
    if (group) group.push(material);
    else groups.set(key, [material]);
  }
  const numbers = new Map<string, number>();
  for (const group of groups.values()) {
    if (group.length < 2) continue;
    group.sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id));
    group.forEach((m, i) => numbers.set(m.id, i + 1));
  }
  return numbers;
}

export function materialLabel(m: Material, numbers: Map<string, number>, pages: string) {
  const number = numbers.get(m.id);
  return number ? m.title + " · #" + number + " · " + m.kind.toUpperCase() + " · " + pages : m.title;
}
