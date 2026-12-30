export type Hex = `#${string}`;
export type Hsv = { h: number; s: number; v: number };

export function isHex(value: unknown): value is Hex {
  return typeof value === "string" && /^#[0-9a-f]{6}$/i.test(value);
}

function channels(hex: string) {
  return [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255);
}

function toHex(rgb: number[]): Hex {
  return `#${rgb.map(c => Math.round(c * 255).toString(16).padStart(2, "0")).join("")}`;
}

// Compare black and white against the fill, independently of the window theme.
export function contrastInk(hex: string) {
  const [r, g, b] = channels(hex).map(c => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return (luminance + 0.05) / 0.05 > 1.05 / (luminance + 0.05) ? "#000000" : "#ffffff";
}

export function mixHex(tint: Hex, base: Hex, weight: number) {
  const background = channels(base);
  return toHex(channels(tint).map((c, i) => c * weight + background[i] * (1 - weight)));
}

// Keep hue when visiting the grayscale edge, so moving back restores the color.
export function hexToHsv(hex: Hex, previousHue = 0): Hsv {
  const [r, g, b] = channels(hex);
  const v = Math.max(r, g, b);
  const d = v - Math.min(r, g, b);
  if (!d) return { h: previousHue, s: 0, v };
  const sector = v === r ? (g - b) / d : v === g ? 2 + (b - r) / d : 4 + (r - g) / d;
  return { h: (sector * 60 + 360) % 360, s: d / v, v };
}

export function hsvToHex({ h, s, v }: Hsv): Hex {
  return toHex([5, 3, 1].map(offset => {
    const k = (offset + h / 60) % 6;
    return v * (1 - s * Math.max(0, Math.min(k, 4 - k, 1)));
  }));
}
