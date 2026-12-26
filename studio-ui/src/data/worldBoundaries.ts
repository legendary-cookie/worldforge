import type { ScaleMode } from "../api";
import { WORLD_COUNTRIES, type RawCountryBoundary } from "./worldCountriesData.ts";

export type GeoJsonPolygon = {
  type: "Polygon";
  coordinates: number[][][];
};

export type GeoJsonMultiPolygon = {
  type: "MultiPolygon";
  coordinates: number[][][][];
};

export type GeoJsonBoundary = GeoJsonPolygon | GeoJsonMultiPolygon;

export interface ParsedBoundaryPolygon {
  outer: [number, number][];
  holes: [number, number][][];
  totalRingVerts: number;
  minLon: number;
  minLat: number;
  maxLon: number;
  maxLat: number;
}

export interface PolygonSectorFeature {
  type: "Feature";
  properties: Record<string, never>;
  geometry: {
    type: "Polygon";
    coordinates: number[][][];
  };
}

export interface PolygonSectorPlan {
  totalSectors: number;
  plannedSectors: number;
  isPolygonFiltered: boolean;
  isExact: boolean;
  budgetExceeded?: boolean;
  coveredKmW: number;
  coveredKmH: number;
  features: PolygonSectorFeature[];
}

const WGS84_A = 6_378_137.0;
const WGS84_F = 1.0 / 298.257_223_563;
const WGS84_E2 = WGS84_F * (2.0 - WGS84_F);
const WGS84_EP2 = WGS84_E2 / (1.0 - WGS84_E2);
const TM_K0 = 0.9996;
const MAX_MERCATOR_LAT = 85.051_128;
const MAX_EXACT_CELLS = 250_000;
const MAX_PLANNER_OPS = 24_000_000;

export const MAX_SECTOR_BUDGET = 4096;
export const MAX_LIVE_OVERPASS_SECTORS = 64;

const ALL_SCALES_ORDERED: ScaleMode[] = [
  "OneToOne",
  "OneToFive",
  "OneToTen",
  "OneToNineteen",
  "OneToFifty",
  "OneToOneHundred",
  "OneToTwoHundredFifty",
];

function scaleDiv(scale: ScaleMode): number {
  switch (scale) {
    case "OneToOne":
      return 1;
    case "OneToFive":
      return 5;
    case "OneToTen":
      return 10;
    case "OneToNineteen":
      return 19;
    case "OneToFifty":
      return 50;
    case "OneToOneHundred":
      return 100;
    case "OneToTwoHundredFifty":
      return 250;
  }
}

function webMercatorXY(latDeg: number, lonDeg: number): [number, number] {
  const lat = Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, latDeg));
  const lon = Math.max(-180, Math.min(180, lonDeg));
  const x = WGS84_A * ((lon * Math.PI) / 180);
  const latRad = (lat * Math.PI) / 180;
  const y = WGS84_A * Math.log(Math.tan(Math.PI / 4 + latRad * 0.5));
  return [x, y];
}

interface SimpleProjector {
  project(lat: number, lon: number): [number, number];
  unproject(x: number, y: number): [number, number];
}

function meridionalArc(phi: number): number {
  const e2 = WGS84_E2;
  const e4 = e2 * e2;
  const e6 = e4 * e2;
  const c0 = 1.0 - e2 / 4.0 - (3.0 * e4) / 64.0 - (5.0 * e6) / 256.0;
  const c2 = (3.0 * e2) / 8.0 + (3.0 * e4) / 32.0 + (45.0 * e6) / 1024.0;
  const c4 = (15.0 * e4) / 256.0 + (45.0 * e6) / 1024.0;
  const c6 = (35.0 * e6) / 3072.0;
  return (
    WGS84_A *
    (c0 * phi -
      c2 * Math.sin(2.0 * phi) +
      c4 * Math.sin(4.0 * phi) -
      c6 * Math.sin(6.0 * phi))
  );
}

/** Exact match to Rust `LocalProjector::new_for_span` (WebMercatorLocal for >12° spans OR |originLat| > 83°, WGS-84 TM otherwise). */
export function makeLocalProjector(
  originLat: number,
  originLon: number,
  spanLonDeg: number
): SimpleProjector {
  const clampedLon = Math.max(-180, Math.min(180, originLon));
  if (Math.abs(spanLonDeg) > 12 || Math.abs(originLat) > 83.0) {
    const clampedLat = Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, originLat));
    const [wx0, wy0] = webMercatorXY(clampedLat, clampedLon);
    const webScale =
      Math.abs(spanLonDeg) > 90
        ? 1.0
        : Math.max(Math.cos((clampedLat * Math.PI) / 180), 0.1);
    return {
      project(lat: number, lon: number): [number, number] {
        const [wx, wy] = webMercatorXY(lat, lon);
        return [(wx - wx0) * webScale, (wy - wy0) * webScale];
      },
      unproject(x: number, y: number): [number, number] {
        const wx = wx0 + x / webScale;
        const wy = wy0 + y / webScale;
        const lonDeg = (wx / WGS84_A) * (180 / Math.PI);
        const latRad = 2 * Math.atan(Math.exp(wy / WGS84_A)) - Math.PI * 0.5;
        const latDeg = Math.max(
          -MAX_MERCATOR_LAT,
          Math.min(MAX_MERCATOR_LAT, (latRad * 180) / Math.PI)
        );
        const lonWrapped = ((((lonDeg + 180) % 360) + 360) % 360) - 180;
        return [latDeg, lonWrapped];
      },
    };
  }

  // Exact WGS-84 6th-order Transverse Mercator (identical to crates/wf-ir/src/projection.rs! P1-03/P1-C)
  const clampedLat = Math.max(-84.0, Math.min(84.0, originLat));
  const originLatRad = (clampedLat * Math.PI) / 180.0;
  const originLonRad = (clampedLon * Math.PI) / 180.0;
  const m0 = meridionalArc(originLatRad);
  const e1 = (1.0 - Math.sqrt(1.0 - WGS84_E2)) / (1.0 + Math.sqrt(1.0 - WGS84_E2));
  const muDenom =
    WGS84_A *
    (1.0 -
      WGS84_E2 / 4.0 -
      (3.0 * WGS84_E2 * WGS84_E2) / 64.0 -
      (5.0 * WGS84_E2 ** 3) / 256.0);

  return {
    project(latDeg: number, lonDeg: number): [number, number] {
      const phi = (Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, latDeg)) * Math.PI) / 180.0;
      const lam = (Math.max(-180.0, Math.min(180.0, lonDeg)) * Math.PI) / 180.0;
      const sinPhi = Math.sin(phi);
      const cosPhi = Math.cos(phi);
      const tanPhi = Math.tan(phi);
      const n = WGS84_A / Math.sqrt(1.0 - WGS84_E2 * sinPhi * sinPhi);
      const t = tanPhi * tanPhi;
      const c = WGS84_EP2 * cosPhi * cosPhi;
      let dlam = lam - originLonRad;
      if (dlam > Math.PI) dlam -= 2.0 * Math.PI;
      else if (dlam < -Math.PI) dlam += 2.0 * Math.PI;
      const a = cosPhi * dlam;
      const a2 = a * a;
      const a3 = a2 * a;
      const a4 = a2 * a2;
      const a5 = a4 * a;
      const a6 = a4 * a2;
      const x =
        TM_K0 *
        n *
        (a +
          ((1.0 - t + c) * a3) / 6.0 +
          ((5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * WGS84_EP2) * a5) / 120.0);
      const m = meridionalArc(phi);
      const y =
        TM_K0 *
        (m -
          m0 +
          n *
            tanPhi *
            (a2 / 2.0 +
              ((5.0 - t + 9.0 * c + 4.0 * c * c) * a4) / 24.0 +
              ((61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * WGS84_EP2) * a6) / 720.0));
      return [x, y];
    },
    unproject(x: number, y: number): [number, number] {
      const m = m0 + y / TM_K0;
      const mu = m / muDenom;
      const phi1 =
        mu +
        ((3.0 * e1) / 2.0 - (27.0 * e1 ** 3) / 32.0) * Math.sin(2.0 * mu) +
        ((21.0 * e1 * e1) / 16.0 - (55.0 * e1 ** 4) / 32.0) * Math.sin(4.0 * mu) +
        ((151.0 * e1 ** 3) / 96.0) * Math.sin(6.0 * mu) +
        ((1097.0 * e1 ** 4) / 512.0) * Math.sin(8.0 * mu);
      const sinP1 = Math.sin(phi1);
      const cosP1 = Math.max(Math.cos(phi1), 1e-6);
      const tanP1 = Math.tan(phi1);
      const n1 = WGS84_A / Math.sqrt(1.0 - WGS84_E2 * sinP1 * sinP1);
      const t1 = tanP1 * tanP1;
      const c1 = WGS84_EP2 * cosP1 * cosP1;
      const r1 = (WGS84_A * (1.0 - WGS84_E2)) / Math.pow(1.0 - WGS84_E2 * sinP1 * sinP1, 1.5);
      const d = x / (n1 * TM_K0);
      const d2 = d * d;
      const d3 = d2 * d;
      const d4 = d2 * d2;
      const d5 = d4 * d;
      const d6 = d4 * d2;
      const latRad =
        phi1 -
        ((n1 * tanP1) / r1) *
          (d2 / 2.0 -
            ((5.0 + 3.0 * t1 + 10.0 * c1 - 4.0 * c1 * c1 - 9.0 * WGS84_EP2) * d4) / 24.0 +
            ((61.0 +
              90.0 * t1 +
              298.0 * c1 +
              45.0 * t1 * t1 -
              252.0 * WGS84_EP2 -
              3.0 * c1 * c1) *
              d6) /
              720.0);
      const lonRad =
        originLonRad +
        (d -
          ((1.0 + 2.0 * t1 + c1) * d3) / 6.0 +
          ((5.0 - 2.0 * c1 + 28.0 * t1 - 3.0 * c1 * c1 + 8.0 * WGS84_EP2 + 24.0 * t1 * t1) * d5) /
            120.0) /
          cosP1;
      const latDeg = Math.max(
        -MAX_MERCATOR_LAT,
        Math.min(MAX_MERCATOR_LAT, (latRad * 180.0) / Math.PI)
      );
      const lonDeg = (((((lonRad * 180.0) / Math.PI) + 180.0) % 360.0) + 360.0) % 360.0 - 180.0;
      return [latDeg, lonDeg];
    },
  };
}

/** Sutherland–Hodgman half-plane clip on longitude X (`keepLeft`: x <= xSplit, else x >= xSplit). */
function clipRingLonHalfPlane(
  ring: number[][],
  xSplit: number,
  keepLeft: boolean
): number[][] | null {
  if (ring.length < 3) return null;
  const inside = (pt: number[]) => (keepLeft ? pt[0] <= xSplit : pt[0] >= xSplit);
  const out: number[][] = [];
  const n = ring.length;
  for (let i = 0; i < n; i++) {
    const cur = ring[i];
    const prev = ring[(i + n - 1) % n];
    const curIn = inside(cur);
    const prevIn = inside(prev);
    if (curIn !== prevIn) {
      const dx = cur[0] - prev[0];
      const t = Math.abs(dx) > 1e-12 ? (xSplit - prev[0]) / dx : 0;
      out.push([xSplit, Number((prev[1] + t * (cur[1] - prev[1])).toFixed(3))]);
    }
    if (curIn) {
      out.push([cur[0], cur[1]]);
    }
  }
  if (out.length < 3) return null;
  const first = out[0];
  const last = out[out.length - 1];
  if (first[0] !== last[0] || first[1] !== last[1]) {
    out.push([first[0], first[1]]);
  }
  return out.length >= 4 ? out : null;
}

function extractPolygonsFromGeometry(geom: unknown): number[][][][] {
  if (!geom || typeof geom !== "object") return [];
  const obj = geom as Record<string, unknown>;
  const type = obj.type;
  if (type === "Polygon" && Array.isArray(obj.coordinates)) {
    return [obj.coordinates as number[][][]];
  }
  if (type === "MultiPolygon" && Array.isArray(obj.coordinates)) {
    return obj.coordinates as number[][][][];
  }
  if (type === "Feature" && obj.geometry) {
    return extractPolygonsFromGeometry(obj.geometry);
  }
  if (type === "FeatureCollection" && Array.isArray(obj.features)) {
    const all: number[][][][] = [];
    for (const f of obj.features) {
      all.push(...extractPolygonsFromGeometry(f));
    }
    return all;
  }
  if (type === "GeometryCollection" && Array.isArray(obj.geometries)) {
    const all: number[][][][] = [];
    for (const g of obj.geometries) {
      all.push(...extractPolygonsFromGeometry(g));
    }
    return all;
  }
  return [];
}

export function mergeGeoJsonBoundaries(geoms: unknown[]): GeoJsonBoundary | null {
  const polys: number[][][][] = [];
  for (const g of geoms) {
    polys.push(...extractPolygonsFromGeometry(g));
  }
  if (polys.length === 0) return null;
  if (polys.length === 1) {
    return { type: "Polygon", coordinates: polys[0] };
  }
  return { type: "MultiPolygon", coordinates: polys };
}

function bboxFromPolys(polys: number[][][][]): [number, number, number, number] {
  let s = 90;
  let w = 180;
  let n = -90;
  let e = -180;
  for (const poly of polys) {
    const outer = poly[0];
    if (!outer) continue;
    for (const pt of outer) {
      if (pt[1] < s) s = pt[1];
      if (pt[1] > n) n = pt[1];
      if (pt[0] < w) w = pt[0];
      if (pt[0] > e) e = pt[0];
    }
  }
  return [
    Number(s.toFixed(3)),
    Number(w.toFixed(3)),
    Number(n.toFixed(3)),
    Number(e.toFixed(3)),
  ];
}

/** Deterministic stable fingerprint for boundary GeoJSON coordinates (P1-06). */
export function boundaryFingerprint(geojson: unknown): string {
  const polys = extractPolygonsFromGeometry(geojson);
  if (polys.length === 0) return "none";
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  const feed = (n: number) => {
    h1 ^= n & 0xff;
    h1 = Math.imul(h1, 0x01000193) >>> 0;
    h2 ^= (n >>> 8) & 0xff;
    h2 = Math.imul(h2, 0x811c9dc5) >>> 0;
  };
  feed(polys.length);
  for (const poly of polys) {
    feed(poly.length);
    for (const ring of poly) {
      feed(ring.length);
      for (const pt of ring) {
        const qlon = Math.round((pt[0] ?? 0) * 1e5) | 0;
        const qlat = Math.round((pt[1] ?? 0) * 1e5) | 0;
        feed(qlon);
        feed(qlon >>> 16);
        feed(qlat);
        feed(qlat >>> 16);
      }
    }
  }
  return `${h1.toString(16).padStart(8, "0")}${h2.toString(16).padStart(8, "0")}`;
}

export interface IdentifiedCountryBoundary extends RawCountryBoundary {
  boundaryId: string;
}

const COUNTRY_BY_ISO = new Map<string, IdentifiedCountryBoundary>();
const COUNTRY_BY_ID = new Map<string, IdentifiedCountryBoundary>();
const IDENTIFIED_COUNTRIES: IdentifiedCountryBoundary[] = [];

{
  // Prioritize primary sovereign states over disputed/secondary sub-entries sharing an ISO code
  // so CY -> Cyprus (not N. Cyprus) and SO -> Somalia (not Somaliland)! (P2-A)
  const isSecondaryTerritory = (name: string): boolean =>
    name.startsWith("N. ") || name === "Somaliland";
  const orderedCountries = [...WORLD_COUNTRIES].sort((a, b) => {
    const sa = isSecondaryTerritory(a.name) ? 1 : 0;
    const sb = isSecondaryTerritory(b.name) ? 1 : 0;
    if (sa !== sb) return sa - sb;
    const areaA = (a.bbox[2] - a.bbox[0]) * (a.bbox[3] - a.bbox[1]);
    const areaB = (b.bbox[2] - b.bbox[0]) * (b.bbox[3] - b.bbox[1]);
    return areaB - areaA;
  });
  const seenIso = new Map<string, number>();
  for (const c of orderedCountries) {
    const baseIso = (c.iso || "XX").trim().toUpperCase();
    const count = seenIso.get(baseIso) ?? 0;
    seenIso.set(baseIso, count + 1);
    const slugName = c.name
      .toUpperCase()
      .replace(/[^A-Z0-9]+/g, "_")
      .replace(/^_|_$/g, "");
    const boundaryId = count === 0 ? baseIso : `${baseIso}_${slugName || count}`;
    const entry: IdentifiedCountryBoundary = { ...c, boundaryId };
    IDENTIFIED_COUNTRIES.push(entry);
    COUNTRY_BY_ID.set(boundaryId, entry);
    if (!COUNTRY_BY_ISO.has(baseIso)) {
      COUNTRY_BY_ISO.set(baseIso, entry);
    }
  }
}

export function getCountryBoundary(isoCode: string): IdentifiedCountryBoundary | null {
  const key = isoCode.trim().toUpperCase();
  if (key === "UK") return COUNTRY_BY_ISO.get("GB") ?? null;
  return COUNTRY_BY_ISO.get(key) ?? null;
}

export function getCountryBoundaryById(boundaryId: string): IdentifiedCountryBoundary | null {
  const key = boundaryId.trim().toUpperCase();
  return COUNTRY_BY_ID.get(key) ?? getCountryBoundary(key);
}

export function getAllCountryBoundaries(): readonly IdentifiedCountryBoundary[] {
  return IDENTIFIED_COUNTRIES;
}

const CONTINENT_CACHE = new Map<
  string,
  { geojson: GeoJsonBoundary; bbox: [number, number, number, number] }
>();

export function getContinentBoundary(
  continentId: string
): { geojson: GeoJsonBoundary; bbox: [number, number, number, number] } | null {
  const cached = CONTINENT_CACHE.get(continentId);
  if (cached) return cached;

  const polys: number[][][][] = [];
  const pushCountry = (c: RawCountryBoundary) => {
    polys.push(...extractPolygonsFromGeometry(c.geom));
  };

  if (continentId === "earth") {
    // Full Planet Earth: every single country & landmass on Earth (all 212 entries incl. Arctic Canada, Greenland, Russia, Antarctica)
    for (const c of WORLD_COUNTRIES) {
      pushCountry(c);
    }
  } else if (continentId === "europe") {
    for (const c of WORLD_COUNTRIES) {
      if (c.iso === "RU") {
        // Clip Russia cleanly along the Ural Mountains (60°E) so Europe frames European Russia without stretching to the Pacific
        for (const poly of extractPolygonsFromGeometry(c.geom)) {
          const clipped = clipRingLonHalfPlane(poly[0], 60.0, true);
          if (clipped && clipped.every((pt) => pt[0] > 0)) {
            polys.push([clipped]);
          }
        }
      } else if (c.cont === "Europe") {
        pushCountry(c);
      }
    }
  } else if (continentId === "asia") {
    for (const c of WORLD_COUNTRIES) {
      if (c.iso === "RU") {
        // Include Asian Russia (Siberia + Far East + Chukotka east of 60°E and past antimeridian < -160°W)
        for (const poly of extractPolygonsFromGeometry(c.geom)) {
          const avgLon =
            poly[0].reduce((acc, pt) => acc + pt[0], 0) / Math.max(1, poly[0].length);
          if (avgLon < -100) {
            polys.push(poly);
          } else {
            const clipped = clipRingLonHalfPlane(poly[0], 60.0, false);
            if (clipped) polys.push([clipped]);
          }
        }
      } else if (c.cont === "Asia") {
        pushCountry(c);
      }
    }
  } else {
    const targetName: Record<string, string> = {
      north_america: "North America",
      south_america: "South America",
      africa: "Africa",
      oceania: "Oceania",
      antarctica: "Antarctica",
    };
    const contName = targetName[continentId];
    if (!contName) return null;
    for (const c of WORLD_COUNTRIES) {
      if (c.cont === contName) {
        pushCountry(c);
      }
    }
  }

  if (polys.length === 0) return null;
  const geojson: GeoJsonBoundary =
    polys.length === 1
      ? { type: "Polygon", coordinates: polys[0] }
      : { type: "MultiPolygon", coordinates: polys };
  const bbox =
    continentId === "earth"
      ? ([-84.8, -180.0, 83.65, 180.0] as [number, number, number, number])
      : bboxFromPolys(polys);
  const res = { geojson, bbox };
  CONTINENT_CACHE.set(continentId, res);
  return res;
}

function pointInRing(px: number, py: number, ring: [number, number][]): boolean {
  if (ring.length < 3) return false;
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const xi = ring[i][0];
    const yi = ring[i][1];
    const xj = ring[j][0];
    const yj = ring[j][1];
    const crosses = yi > py !== yj > py;
    if (crosses) {
      const denom = Math.abs(yj - yi) < 1e-12 ? (yj >= yi ? 1e-12 : -1e-12) : yj - yi;
      const xInt = xi + ((py - yi) * (xj - xi)) / denom;
      if (px < xInt) inside = !inside;
    }
  }
  return inside;
}

export function parseBoundaryPolygons(geojson: unknown): ParsedBoundaryPolygon[] {
  const rawPolys = extractPolygonsFromGeometry(geojson);
  const out: ParsedBoundaryPolygon[] = [];
  for (const poly of rawPolys) {
    if (!poly[0] || poly[0].length < 3) continue;
    const outer: [number, number][] = poly[0].map((p) => [p[0], p[1]]);
    let minLon = Infinity;
    let maxLon = -Infinity;
    let minLat = Infinity;
    let maxLat = -Infinity;
    for (const [lon, lat] of outer) {
      if (lon < minLon) minLon = lon;
      if (lon > maxLon) maxLon = lon;
      if (lat < minLat) minLat = lat;
      if (lat > maxLat) maxLat = lat;
    }
    const holes: [number, number][][] = [];
    let totalRingVerts = outer.length;
    for (let h = 1; h < poly.length; h++) {
      if (poly[h] && poly[h].length >= 3) {
        const hr: [number, number][] = poly[h].map((p) => [p[0], p[1]]);
        totalRingVerts += hr.length;
        holes.push(hr);
      }
    }
    out.push({ outer, holes, totalRingVerts, minLon, minLat, maxLon, maxLat });
  }
  return out;
}

export function pointInParsedPolygons(
  lon: number,
  lat: number,
  polys: ParsedBoundaryPolygon[]
): boolean {
  for (const p of polys) {
    if (lon < p.minLon || lon > p.maxLon || lat < p.minLat || lat > p.maxLat) continue;
    if (pointInRing(lon, lat, p.outer) && !p.holes.some((h) => pointInRing(lon, lat, h))) {
      return true;
    }
  }
  return false;
}

function segmentsIntersect(
  a: [number, number],
  b: [number, number],
  c: [number, number],
  d: [number, number]
): boolean {
  const orient = (p: [number, number], q: [number, number], r: [number, number]) =>
    (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
  const onSeg = (p: [number, number], q: [number, number], r: [number, number]) =>
    q[0] >= Math.min(p[0], r[0]) - 1e-12 &&
    q[0] <= Math.max(p[0], r[0]) + 1e-12 &&
    q[1] >= Math.min(p[1], r[1]) - 1e-12 &&
    q[1] <= Math.max(p[1], r[1]) + 1e-12;
  const o1 = orient(a, b, c);
  const o2 = orient(a, b, d);
  const o3 = orient(c, d, a);
  const o4 = orient(c, d, b);
  if ((o1 > 0) !== (o2 > 0) && (o3 > 0) !== (o4 > 0)) return true;
  return (
    (Math.abs(o1) < 1e-12 && onSeg(a, c, b)) ||
    (Math.abs(o2) < 1e-12 && onSeg(a, d, b)) ||
    (Math.abs(o3) < 1e-12 && onSeg(c, a, d)) ||
    (Math.abs(o4) < 1e-12 && onSeg(c, b, d))
  );
}

function rectIntersectsPolygons(
  w: number,
  s: number,
  e: number,
  n: number,
  polys: ParsedBoundaryPolygon[],
  opsCounter?: { ops: number }
): boolean {
  const cx = (w + e) * 0.5;
  const cy = (s + n) * 0.5;
  const rectEdges: [[number, number], [number, number]][] = [
    [
      [w, s],
      [e, s],
    ],
    [
      [e, s],
      [e, n],
    ],
    [
      [e, n],
      [w, n],
    ],
    [
      [w, n],
      [w, s],
    ],
  ];
  for (const poly of polys) {
    if (opsCounter) {
      opsCounter.ops += 1;
      if (opsCounter.ops > MAX_PLANNER_OPS) return false;
    }
    if (poly.maxLon < w || poly.minLon > e || poly.maxLat < s || poly.minLat > n) {
      continue;
    }
    // 1. Center inside polygon (Jordan Curve Theorem: if center is outside and no vertex lies
    //    in rect and no edge crosses rect boundary, the entire rect is outside — 3x faster!)
    if (opsCounter) {
      opsCounter.ops += poly.totalRingVerts;
      if (opsCounter.ops > MAX_PLANNER_OPS) return false;
    }
    if (pointInRing(cx, cy, poly.outer) && !poly.holes.some((h) => pointInRing(cx, cy, h))) {
      return true;
    }
    if (opsCounter) {
      opsCounter.ops += poly.totalRingVerts;
      if (opsCounter.ops > MAX_PLANNER_OPS) return false;
    }
    // Check BOTH outer AND hole vertices/edges so land strips between holes are NEVER omitted (P1-A + P0-B)!
    const allRings: [number, number][][] = [poly.outer, ...poly.holes];
    for (const ring of allRings) {
      for (const [vx, vy] of ring) {
        if (vx >= w && vx <= e && vy >= s && vy <= n) return true;
      }
    }
    for (const ring of allRings) {
      const len = ring.length;
      for (let i = 0; i < len; i++) {
        const p0 = ring[i];
        const p1 = ring[(i + 1) % len];
        if (
          Math.max(p0[0], p1[0]) < w ||
          Math.min(p0[0], p1[0]) > e ||
          Math.max(p0[1], p1[1]) < s ||
          Math.min(p0[1], p1[1]) > n
        ) {
          continue;
        }
        if (opsCounter) {
          opsCounter.ops += 4;
          if (opsCounter.ops > MAX_PLANNER_OPS) return false;
        }
        for (const [r0, r1] of rectEdges) {
          if (segmentsIntersect(p0, p1, r0, r1)) return true;
        }
      }
    }
  }
  return false;
}

const PARSED_COUNTRY_INDEX: {
  country: IdentifiedCountryBoundary;
  polys: ParsedBoundaryPolygon[];
  areaApprox: number;
}[] = IDENTIFIED_COUNTRIES.map((country) => {
  const [s, w, n, e] = country.bbox;
  return {
    country,
    polys: parseBoundaryPolygons(country.geom),
    areaApprox: Math.max(1e-6, (n - s) * (e - w)),
  };
}).sort((a, b) => a.areaApprox - b.areaApprox);

/** Instant offline hit-test returning the real country/territory (with unique boundaryId) at `(lat, lon)`. */
export function findCountryAtPoint(lat: number, lon: number): IdentifiedCountryBoundary | null {
  for (const item of PARSED_COUNTRY_INDEX) {
    const [s, w, n, e] = item.country.bbox;
    if (lat < s || lat > n || lon < w || lon > e) continue;
    if (pointInParsedPolygons(lon, lat, item.polys)) {
      return item.country;
    }
  }
  return null;
}

/** Matches Rust `cell_geo_intervals`: unprojects 4 corners + 4 midpoints and splits ±180° crossings into BOTH fragments! */
function cellGeoIntervals(
  proj: SimpleProjector,
  tx: number,
  ty: number,
  tileSpanM: number
): [number, number, number, number][] {
  const x0 = tx * tileSpanM;
  const y0 = ty * tileSpanM;
  const x1 = x0 + tileSpanM;
  const y1 = y0 + tileSpanM;
  const xm = x0 + tileSpanM * 0.5;
  const ym = y0 + tileSpanM * 0.5;
  const samples = [
    proj.unproject(x0, y0),
    proj.unproject(x1, y0),
    proj.unproject(x1, y1),
    proj.unproject(x0, y1),
    proj.unproject(xm, y0),
    proj.unproject(xm, y1),
    proj.unproject(x0, ym),
    proj.unproject(x1, ym),
  ];
  let cellS = Infinity;
  let cellN = -Infinity;
  let minLon = Infinity;
  let maxLon = -Infinity;
  for (const [lat, lon] of samples) {
    if (lat < cellS) cellS = lat;
    if (lat > cellN) cellN = lat;
    if (lon < minLon) minLon = lon;
    if (lon > maxLon) maxLon = lon;
  }
  cellS = Math.max(-85.0, Math.min(84.999, cellS));
  cellN = Math.max(cellS + 1e-6, Math.min(85.0, cellN));

  if (maxLon - minLon > 180.0) {
    let eastW = Infinity;
    let westE = -Infinity;
    for (const [, lon] of samples) {
      if (lon >= 0) {
        if (lon < eastW) eastW = lon;
      } else {
        if (lon > westE) westE = lon;
      }
    }
    const out: [number, number, number, number][] = [];
    if (Number.isFinite(eastW) && eastW < 180.0 - 1e-6) {
      out.push([cellS, Math.max(-180.0, Math.min(179.999, eastW)), cellN, 180.0]);
    }
    if (Number.isFinite(westE) && westE > -180.0 + 1e-6) {
      out.push([cellS, -180.0, cellN, Math.max(-179.999, Math.min(180.0, westE))]);
    }
    return out.length > 0 ? out : [[cellS, -180.0, cellN, 180.0]];
  }
  const w = Math.max(-180.0, Math.min(179.999, minLon));
  const e = Math.max(w + 1e-6, Math.min(180.0, maxLon));
  return [[cellS, w, cellN, e]];
}

/**
 * Computes the exact polygon-filtered land-only sector grid matching Rust `select_polygon_tiles_cancellable`.
 * Uses identical 64×64 spatial indexing, exact WGS-84 TM / Web Mercator projection, all-vertex extent,
 * dual antimeridian intervals, and explicit `isExact` tracking!
 */
export function computePolygonSectorPlan(
  geojson: unknown,
  bbox: [number, number, number, number],
  scale: ScaleMode,
  maxTiles: number,
  anchor: [number, number],
  includeFeatures = true
): PolygonSectorPlan {
  const polys = parseBoundaryPolygons(geojson);
  const div = scaleDiv(scale);
  const tileSpanM = 4000.0 * div;
  const budget = Math.max(1, Math.min(MAX_SECTOR_BUDGET, Math.round(maxTiles)));

  if (polys.length === 0) {
    const [south, west, north, east] = bbox;
    const latMid = (south + north) * 0.5;
    const widthKm =
      (Math.abs(east - west) * 111.32 * Math.max(Math.cos((latMid * Math.PI) / 180), 0.1)) / div;
    const heightKm = (Math.abs(north - south) * 111.32) / div;
    const cols = Math.max(1, Math.ceil(widthKm / 4));
    const rows = Math.max(1, Math.ceil(heightKm / 4));
    const totalSectors = cols * rows;
    const plannedSectors = Math.min(totalSectors, budget);
    const sideKm = 4 * div;
    const aspect = cols / rows;
    const takeCols = Math.max(1, Math.min(cols, Math.round(Math.sqrt(plannedSectors * aspect))));
    const takeRows = Math.max(1, Math.min(rows, Math.ceil(plannedSectors / takeCols)));
    return {
      totalSectors,
      plannedSectors,
      isPolygonFiltered: false,
      isExact: true,
      coveredKmW: Math.min(widthKm * div, takeCols * sideKm),
      coveredKmH: Math.min(heightKm * div, takeRows * sideKm),
      features: [],
    };
  }

  let minLat = Infinity;
  let maxLat = -Infinity;
  let minLon = Infinity;
  let maxLon = -Infinity;
  for (const p of polys) {
    if (p.minLat < minLat) minLat = p.minLat;
    if (p.maxLat > maxLat) maxLat = p.maxLat;
    if (p.minLon < minLon) minLon = p.minLon;
    if (p.maxLon > maxLon) maxLon = p.maxLon;
  }
  const south = Math.max(-85.0, Math.min(84.9, minLat));
  const north = Math.max(south + 1e-4, Math.min(85.0, maxLat));
  const west = Math.max(-180.0, Math.min(179.9, minLon));
  const east = Math.max(west + 1e-4, Math.min(180.0, maxLon));
  const spanLon = Math.abs(east - west);

  const proj = makeLocalProjector(south, west, spanLon);

  // Project ALL polygon outer vertices + bbox corners/midpoints (matches Rust P1-03!)
  let minPx = Infinity;
  let maxPx = -Infinity;
  let minPy = Infinity;
  let maxPy = -Infinity;
  const midLon = (west + east) * 0.5;
  const midLat = (south + north) * 0.5;
  const seeds: [number, number][] = [
    [south, west],
    [south, east],
    [north, west],
    [north, east],
    [south, midLon],
    [north, midLon],
    [midLat, west],
    [midLat, east],
  ];
  for (const [lat, lon] of seeds) {
    const [px, py] = proj.project(lat, lon);
    if (px < minPx) minPx = px;
    if (px > maxPx) maxPx = px;
    if (py < minPy) minPy = py;
    if (py > maxPy) maxPy = py;
  }
  for (const p of polys) {
    for (const [lon, lat] of p.outer) {
      const [px, py] = proj.project(lat, lon);
      if (px < minPx) minPx = px;
      if (px > maxPx) maxPx = px;
      if (py < minPy) minPy = py;
      if (py > maxPy) maxPy = py;
    }
  }
  const txGridMin = Math.floor(minPx / tileSpanM);
  const txGridMax = Math.max(txGridMin, Math.ceil(maxPx / tileSpanM) - 1);
  const tyGridMin = Math.floor(minPy / tileSpanM);
  const tyGridMax = Math.max(tyGridMin, Math.ceil(maxPy / tileSpanM) - 1);
  const totalCols = txGridMax - txGridMin + 1;
  const totalRows = tyGridMax - tyGridMin + 1;
  const totalCells = totalCols * totalRows;

  const [ax, ay] = proj.project(
    Math.max(south, Math.min(north, anchor[0])),
    Math.max(west, Math.min(east, anchor[1]))
  );
  const anchorTx = Math.max(txGridMin, Math.min(txGridMax, Math.floor(ax / tileSpanM)));
  const anchorTy = Math.max(tyGridMin, Math.min(tyGridMax, Math.floor(ay / tileSpanM)));

  // 64×64 spatial bucket index matching Rust so exact 250k scans finish in milliseconds!
  const gridN = 64;
  const invDx = gridN / Math.max(1e-6, east - west);
  const invDy = gridN / Math.max(1e-6, north - south);
  const buckets: number[][] = Array.from({ length: gridN * gridN }, () => []);
  for (let pi = 0; pi < polys.length; pi++) {
    const poly = polys[pi];
    const bx0 = Math.max(0, Math.min(gridN - 1, Math.floor((poly.minLon - west) * invDx)));
    const bx1 = Math.max(0, Math.min(gridN - 1, Math.floor((poly.maxLon - west) * invDx)));
    const by0 = Math.max(0, Math.min(gridN - 1, Math.floor((poly.minLat - south) * invDy)));
    const by1 = Math.max(0, Math.min(gridN - 1, Math.floor((poly.maxLat - south) * invDy)));
    for (let by = by0; by <= by1; by++) {
      const row = by * gridN;
      for (let bx = bx0; bx <= bx1; bx++) {
        buckets[row + bx].push(pi);
      }
    }
  }
  const stamps = new Int32Array(polys.length);
  let curStamp = 0;
  const opsCounter = { ops: 0 };
  const rectHitsSpatial = (w: number, s: number, e: number, n: number): boolean => {
    const bx0 = Math.max(0, Math.min(gridN - 1, Math.floor((w - west) * invDx)));
    const bx1 = Math.max(0, Math.min(gridN - 1, Math.floor((e - west) * invDx)));
    const by0 = Math.max(0, Math.min(gridN - 1, Math.floor((s - south) * invDy)));
    const by1 = Math.max(0, Math.min(gridN - 1, Math.floor((n - south) * invDy)));
    curStamp += 1;
    const cands: ParsedBoundaryPolygon[] = [];
    for (let by = by0; by <= by1; by++) {
      const row = by * gridN;
      for (let bx = bx0; bx <= bx1; bx++) {
        const b = buckets[row + bx];
        for (let k = 0; k < b.length; k++) {
          const idx = b[k];
          if (stamps[idx] !== curStamp) {
            stamps[idx] = curStamp;
            cands.push(polys[idx]);
          }
        }
      }
    }
    if (cands.length === 0) return false;
    return rectIntersectsPolygons(w, s, e, n, cands, opsCounter);
  };

  const totalPolyVerts = polys.reduce((acc, p) => acc + p.totalRingVerts, 0);
  let totalBucketVerts = 0;
  for (let i = 0; i < buckets.length; i++) {
    const b = buckets[i];
    for (let k = 0; k < b.length; k++) {
      totalBucketVerts += polys[b[k]].totalRingVerts;
    }
  }
  const avgBucketVerts = Math.max(1, totalBucketVerts / Math.max(1, buckets.length));
  const EXACT_FALLBACK_OPS = Math.floor(MAX_PLANNER_OPS / 2);
  const estExactOps = totalCells * avgBucketVerts * 2.5;
  const useExact = totalCells <= MAX_EXACT_CELLS && estExactOps <= MAX_PLANNER_OPS * 0.5;

  let isExact = useExact;
  let budgetExceeded = false;
  let estimatedTotalOverride: number | null = null;

  const matched: {
    tx: number;
    ty: number;
    rects: [number, number, number, number][];
  }[] = [];

  const testCell = (tx: number, ty: number): boolean => {
    if (opsCounter.ops > MAX_PLANNER_OPS) {
      budgetExceeded = true;
      isExact = false;
      return false;
    }
    const intervals = cellGeoIntervals(proj, tx, ty, tileSpanM);
    for (const [cs, cw, cn, ce] of intervals) {
      if (rectHitsSpatial(cw, cs, ce, cn)) {
        matched.push({ tx, ty, rects: intervals });
        return true;
      }
      if (opsCounter.ops > MAX_PLANNER_OPS) {
        budgetExceeded = true;
        isExact = false;
        return false;
      }
    }
    return false;
  };

  let runApprox = !useExact;
  if (useExact) {
    scanGrid: for (let ty = tyGridMin; ty <= tyGridMax; ty++) {
      for (let tx = txGridMin; tx <= txGridMax; tx++) {
        if (opsCounter.ops > EXACT_FALLBACK_OPS) {
          matched.length = 0;
          isExact = false;
          budgetExceeded = false;
          runApprox = true;
          break scanGrid;
        }
        testCell(tx, ty);
        if (budgetExceeded || opsCounter.ops > EXACT_FALLBACK_OPS) {
          matched.length = 0;
          isExact = false;
          budgetExceeded = false;
          runApprox = true;
          break scanGrid;
        }
      }
    }
  }
  if (runApprox) {
    isExact = false;
    const remainingOps = Math.max(0, MAX_PLANNER_OPS - opsCounter.ops);
    const maxSamplePts = Math.floor(remainingOps / 4 / Math.max(1, totalPolyVerts));
    const samples =
      totalPolyVerts > 8000 || maxSamplePts < 256
        ? 8
        : totalPolyVerts > 2000 || maxSamplePts < 1024
          ? 16
          : 32;
    let hits = 0;
    outerSample: for (let sy = 0; sy < samples; sy++) {
      const lat = south + ((north - south) * (sy + 0.5)) / samples;
      for (let sx = 0; sx < samples; sx++) {
        const lon = west + ((east - west) * (sx + 0.5)) / samples;
        for (const p of polys) {
          opsCounter.ops += 1;
          if (lon < p.minLon || lon > p.maxLon || lat < p.minLat || lat > p.maxLat) continue;
          opsCounter.ops += p.totalRingVerts;
          if (opsCounter.ops > MAX_PLANNER_OPS) {
            budgetExceeded = true;
            break outerSample;
          }
          if (pointInRing(lon, lat, p.outer) && !p.holes.some((h) => pointInRing(lon, lat, h))) {
            hits++;
            break;
          }
        }
      }
    }
    const ratio = Math.max(0.03, Math.min(1.0, hits / (samples * samples)));
    estimatedTotalOverride = Math.max(budget, Math.round(totalCells * ratio));

    if (!budgetExceeded) {
      const half = Math.max(16, Math.min(128, Math.ceil(Math.sqrt(budget)) * 3));
      const x0 = Math.max(txGridMin, anchorTx - half);
      const x1 = Math.min(txGridMax, anchorTx + half);
      const y0 = Math.max(tyGridMin, anchorTy - half);
      const y1 = Math.min(tyGridMax, anchorTy + half);
      const maxR = Math.max(0, anchorTx - x0, x1 - anchorTx, anchorTy - y0, y1 - anchorTy);
      const SPIRAL_SOFT_OPS = Math.floor((MAX_PLANNER_OPS * 7) / 8);
      const minSoftMatches = Math.min(budget, 64);
      const allowSoftStop = totalPolyVerts <= 15_000;
      let stopRing: number | null = null;
      spiralScan: for (let r = 0; r <= maxR; r++) {
        if (r === 0) {
          if (anchorTx >= x0 && anchorTx <= x1 && anchorTy >= y0 && anchorTy <= y1) {
            testCell(anchorTx, anchorTy);
            if (budgetExceeded) break spiralScan;
          }
        } else {
          const rx0 = Math.max(x0, anchorTx - r);
          const rx1 = Math.min(x1, anchorTx + r);
          const ry0 = Math.max(y0, anchorTy - r);
          const ry1 = Math.min(y1, anchorTy + r);
          if (anchorTy - r >= y0) {
            for (let tx = rx0; tx <= rx1; tx++) {
              if (allowSoftStop && opsCounter.ops >= SPIRAL_SOFT_OPS && matched.length >= minSoftMatches) {
                break spiralScan;
              }
              testCell(tx, anchorTy - r);
              if (budgetExceeded) break spiralScan;
            }
          }
          if (anchorTy + r <= y1) {
            for (let tx = rx0; tx <= rx1; tx++) {
              if (allowSoftStop && opsCounter.ops >= SPIRAL_SOFT_OPS && matched.length >= minSoftMatches) {
                break spiralScan;
              }
              testCell(tx, anchorTy + r);
              if (budgetExceeded) break spiralScan;
            }
          }
          const innerY0 = Math.max(ry0, anchorTy - r + 1);
          const innerY1 = Math.min(ry1, anchorTy + r - 1);
          if (innerY0 <= innerY1) {
            if (anchorTx - r >= x0) {
              for (let ty = innerY0; ty <= innerY1; ty++) {
                if (allowSoftStop && opsCounter.ops >= SPIRAL_SOFT_OPS && matched.length >= minSoftMatches) {
                  break spiralScan;
                }
                testCell(anchorTx - r, ty);
                if (budgetExceeded) break spiralScan;
              }
            }
            if (anchorTx + r <= x1) {
              for (let ty = innerY0; ty <= innerY1; ty++) {
                if (allowSoftStop && opsCounter.ops >= SPIRAL_SOFT_OPS && matched.length >= minSoftMatches) {
                  break spiralScan;
                }
                testCell(anchorTx + r, ty);
                if (budgetExceeded) break spiralScan;
              }
            }
          }
        }
        if (matched.length >= budget && stopRing === null) {
          stopRing = Math.min(Math.ceil(r * 1.15), r + 6);
        }
        if (stopRing !== null && r >= stopRing) {
          break spiralScan;
        }
      }
    }
  }

  if (matched.length === 0) {
    // Empty-match fallback snap must NEVER claim exact coverage (P1-C)!
    isExact = false;
    let bestLat = Math.max(south, Math.min(north, anchor[0]));
    let bestLon = Math.max(west, Math.min(east, anchor[1]));
    let bestD2 = Infinity;
    for (const p of polys) {
      for (const [lon, lat] of p.outer) {
        const d2 = (lat - anchor[0]) ** 2 + (lon - anchor[1]) ** 2;
        if (d2 < bestD2) {
          bestD2 = d2;
          bestLat = lat;
          bestLon = lon;
        }
      }
    }
    const [bx, by] = proj.project(bestLat, bestLon);
    const snapTx = Math.max(txGridMin, Math.min(txGridMax, Math.floor(bx / tileSpanM)));
    const snapTy = Math.max(tyGridMin, Math.min(tyGridMax, Math.floor(by / tileSpanM)));
    matched.push({
      tx: snapTx,
      ty: snapTy,
      rects: cellGeoIntervals(proj, snapTx, snapTy, tileSpanM),
    });
  }

  const totalSectors = Math.max(matched.length, estimatedTotalOverride ?? matched.length);
  let taken = matched;
  if (matched.length > budget) {
    taken = [...matched]
      .sort((a, b) => {
        const da = (a.tx - anchorTx) ** 2 + (a.ty - anchorTy) ** 2;
        const db = (b.tx - anchorTx) ** 2 + (b.ty - anchorTy) ** 2;
        return da !== db ? da - db : a.ty !== b.ty ? a.ty - b.ty : a.tx - b.tx;
      })
      .slice(0, budget);
  }

  let minTakenTx = Infinity;
  let maxTakenTx = -Infinity;
  let minTakenTy = Infinity;
  let maxTakenTy = -Infinity;
  for (const t of taken) {
    if (t.tx < minTakenTx) minTakenTx = t.tx;
    if (t.tx > maxTakenTx) maxTakenTx = t.tx;
    if (t.ty < minTakenTy) minTakenTy = t.ty;
    if (t.ty > maxTakenTy) maxTakenTy = t.ty;
  }
  const sideKm = 4 * div;
  const coveredKmW = (maxTakenTx - minTakenTx + 1) * sideKm;
  const coveredKmH = (maxTakenTy - minTakenTy + 1) * sideKm;

  // Emit BOTH east & west preview polygons for antimeridian-straddling tiles (P1-02)!
  const features: PolygonSectorFeature[] = [];
  if (includeFeatures) {
    const stride = taken.length > 1500 ? Math.ceil(taken.length / 1500) : 1;
    for (let i = 0; i < taken.length; i += stride) {
      for (const [rs, rw, rn, re] of taken[i].rects) {
        features.push({
          type: "Feature",
          properties: {},
          geometry: {
            type: "Polygon",
            coordinates: [
              [
                [rw, rs],
                [re, rs],
                [re, rn],
                [rw, rn],
                [rw, rs],
              ],
            ],
          },
        });
      }
    }
  }

  return {
    totalSectors,
    plannedSectors: taken.length,
    isPolygonFiltered: true,
    isExact,
    budgetExceeded,
    coveredKmW,
    coveredKmH,
    features,
  };
}

/**
 * Finds the finest ScaleMode with an EXACT, within-budget 100% full-coverage plan within `maxBudget` (default 4,096 sectors).
 * Never recommends an approximate or work-budget-rejected scale as 100% coverage (P1-01/P1-D)!
 */
export function recommendFullCoverageScale(
  geojson: unknown,
  bbox: [number, number, number, number],
  anchor: [number, number],
  maxBudget = MAX_SECTOR_BUDGET
): { scale: ScaleMode; sectors: number; isExact: boolean } {
  let last: { scale: ScaleMode; sectors: number; isExact: boolean } = {
    scale: "OneToTwoHundredFifty",
    sectors: 1,
    isExact: true,
  };
  for (const s of ALL_SCALES_ORDERED) {
    const plan = computePolygonSectorPlan(geojson, bbox, s, maxBudget, anchor, false);
    last = { scale: s, sectors: plan.totalSectors, isExact: plan.isExact && !plan.budgetExceeded };
    if (plan.isExact && !plan.budgetExceeded && plan.totalSectors <= maxBudget) {
      return last;
    }
  }
  return last;
}
