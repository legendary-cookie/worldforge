import type { ScaleMode } from "./api";

/** Short deterministic FNV-1a 32-bit hex hash to prevent project slug collisions. */
export function shortHash(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0").slice(0, 6);
}

/**
 * Generates a collision-free filesystem-safe project slug preserving sign letters
 * (n/s/e/w) for coordinate labels and appending a deterministic hash of name + bbox.
 */
export function slugify(
  name: string,
  bbox?: [number, number, number, number]
): string {
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "_")
      .replace(/^_+|_+$/g, "")
      .slice(0, 24) || "worldforge_region";
  const key = bbox
    ? `${name}|${bbox.map((v) => v.toFixed(4)).join(",")}`
    : name;
  return `${base}_${shortHash(key)}`;
}

export function formatCustomPlaceName(lat: number, lon: number): string {
  const latDir = lat >= 0 ? "N" : "S";
  const lonDir = lon >= 0 ? "E" : "W";
  return `Custom ${Math.abs(lat).toFixed(2)}${latDir} ${Math.abs(lon).toFixed(2)}${lonDir}`;
}

export function formatScale(s: ScaleMode): string {
  switch (s) {
    case "OneToOne":
      return "1:1";
    case "OneToFive":
      return "1:5";
    case "OneToTen":
      return "1:10";
    case "OneToNineteen":
      return "1:19";
  }
}

/** Matches backend `compute_grid_slice` so 2D Atlas grid previews built sectors faithfully. */
export function computeGridSlice(
  cols: number,
  rows: number,
  maxTiles: number
): [number, number] {
  const c = Math.max(1, cols);
  const r = Math.max(1, rows);
  const budget = Math.max(1, maxTiles);
  if (c * r <= budget) {
    return [c, r];
  }
  const aspect = c / r;
  let tc = Math.max(1, Math.min(Math.min(c, budget), Math.round(Math.sqrt(budget * aspect))));
  let tr = Math.max(1, Math.min(r, Math.floor(budget / tc)));
  if (tc < c && (tc + 1) * tr <= budget) {
    tc = Math.min(c, Math.floor(budget / tr));
  }
  if (tr < r && tc * (tr + 1) <= budget) {
    tr = Math.min(r, Math.floor(budget / tc));
  }
  return [Math.max(1, tc), Math.max(1, tr)];
}
