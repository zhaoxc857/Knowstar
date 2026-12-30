// Shared by compact labels before the math renderer has loaded.
export const SCRIPT = /[_^²³¹⁰⁴-⁹⁺⁻⁼⁽⁾ⁿⁱ₀-₉₊-₎ₐ-ₜᵢⱼᵣᵤᵥ]/;
export const mayContainMath = (s: string) => SCRIPT.test(s) || /[$\\]|<(?:su[bp]|u|br *\/?)>/i.test(s);
