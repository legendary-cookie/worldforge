import type { ScaleMode } from "../api";
import {
  getContinentBoundary,
  getCountryBoundary,
  mergeGeoJsonBoundaries,
} from "./worldBoundaries.ts";

export type AtlasScope = "continent" | "country" | "region" | "city";

export interface AtlasPlace {
  id: string;
  name: string;
  parent?: string;
  scope: AtlasScope;
  countryCode?: string;
  areaKm2: number;
  recommendedScale: ScaleMode;
  /** [south, west, north, east] */
  bbox: [number, number, number, number];
  /** [lat, lon] */
  center: [number, number];
  geojson?: unknown;
}

const RAW_ATLAS_PLACES: AtlasPlace[] = [
  // Continents & Full Planet Earth (true Arctic & Antarctic bounds — no 72°N cutoffs!)
  { id: "earth", name: "Earth — Full Planet", scope: "continent", areaKm2: 148940000, recommendedScale: "OneToTwoHundredFifty", bbox: [-84.8, -180.0, 83.65, 180.0], center: [20.0, 10.0] },
  { id: "europe", name: "Europe", scope: "continent", areaKm2: 10180000, recommendedScale: "OneToFifty", bbox: [34.8, -24.5, 80.7, 60.0], center: [54.0, 16.0] },
  { id: "north_america", name: "North America", scope: "continent", areaKm2: 24709000, recommendedScale: "OneToOneHundred", bbox: [7.2, -168.1, 83.65, -12.2], center: [52.0, -95.0] },
  { id: "asia", name: "Asia", scope: "continent", areaKm2: 44579000, recommendedScale: "OneToOneHundred", bbox: [-11.0, 26.0, 81.3, 180.0], center: [42.0, 100.0] },
  { id: "south_america", name: "South America", scope: "continent", areaKm2: 17840000, recommendedScale: "OneToOneHundred", bbox: [-56.0, -82.0, 13.0, -34.0], center: [-15.0, -58.0] },
  { id: "africa", name: "Africa", scope: "continent", areaKm2: 30370000, recommendedScale: "OneToOneHundred", bbox: [-35.0, -18.0, 37.5, 51.5], center: [2.0, 20.0] },
  { id: "oceania", name: "Oceania", scope: "continent", areaKm2: 8525989, recommendedScale: "OneToFifty", bbox: [-47.5, 112.0, -10.0, 179.0], center: [-25.0, 135.0] },
  { id: "antarctica", name: "Antarctica", scope: "continent", areaKm2: 14200000, recommendedScale: "OneToTwoHundredFifty", bbox: [-84.8, -180.0, -63.2, 180.0], center: [-76.0, 0.0] },

  // Countries (hydrated with real Natural Earth GeoJSON boundaries!)
  { id: "de", name: "Germany", parent: "Europe", scope: "country", countryCode: "DE", areaKm2: 357588, recommendedScale: "OneToNineteen", bbox: [47.27, 5.87, 55.06, 15.04], center: [51.16, 10.45] },
  { id: "fr", name: "France", parent: "Europe", scope: "country", countryCode: "FR", areaKm2: 551695, recommendedScale: "OneToNineteen", bbox: [41.33, -5.14, 51.15, 9.56], center: [46.23, 2.21] },
  { id: "ch", name: "Switzerland", parent: "Europe", scope: "country", countryCode: "CH", areaKm2: 41285, recommendedScale: "OneToFive", bbox: [45.82, 5.96, 47.81, 10.49], center: [46.82, 8.23] },
  { id: "it", name: "Italy", parent: "Europe", scope: "country", countryCode: "IT", areaKm2: 301340, recommendedScale: "OneToNineteen", bbox: [36.65, 6.63, 47.09, 18.52], center: [41.87, 12.57] },
  { id: "es", name: "Spain", parent: "Europe", scope: "country", countryCode: "ES", areaKm2: 505990, recommendedScale: "OneToNineteen", bbox: [36.0, -9.3, 43.79, 3.33], center: [40.46, -3.75] },
  { id: "uk", name: "United Kingdom", parent: "Europe", scope: "country", countryCode: "GB", areaKm2: 243610, recommendedScale: "OneToTen", bbox: [49.96, -8.18, 60.85, 1.76], center: [54.5, -2.5] },
  { id: "no", name: "Norway", parent: "Europe", scope: "country", countryCode: "NO", areaKm2: 385207, recommendedScale: "OneToNineteen", bbox: [57.96, 4.5, 80.7, 31.3], center: [64.5, 11.5] },
  { id: "se", name: "Sweden", parent: "Europe", scope: "country", countryCode: "SE", areaKm2: 450295, recommendedScale: "OneToNineteen", bbox: [55.34, 11.11, 69.06, 24.17], center: [62.0, 16.0] },
  { id: "fi", name: "Finland", parent: "Europe", scope: "country", countryCode: "FI", areaKm2: 338455, recommendedScale: "OneToNineteen", bbox: [59.8, 20.5, 70.1, 31.6], center: [64.5, 26.0] },
  { id: "is", name: "Iceland", parent: "Europe", scope: "country", countryCode: "IS", areaKm2: 103000, recommendedScale: "OneToTen", bbox: [63.4, -24.5, 66.55, -13.5], center: [64.96, -19.02] },
  { id: "pl", name: "Poland", parent: "Europe", scope: "country", countryCode: "PL", areaKm2: 312696, recommendedScale: "OneToNineteen", bbox: [49.0, 14.12, 54.84, 24.15], center: [51.92, 19.15] },
  { id: "at", name: "Austria", parent: "Europe", scope: "country", countryCode: "AT", areaKm2: 83871, recommendedScale: "OneToTen", bbox: [46.37, 9.53, 49.02, 17.16], center: [47.52, 14.55] },
  { id: "nl", name: "Netherlands", parent: "Europe", scope: "country", countryCode: "NL", areaKm2: 41850, recommendedScale: "OneToFive", bbox: [50.75, 3.36, 53.55, 7.23], center: [52.13, 5.29] },
  { id: "be", name: "Belgium", parent: "Europe", scope: "country", countryCode: "BE", areaKm2: 30528, recommendedScale: "OneToFive", bbox: [49.5, 2.55, 51.5, 6.4], center: [50.5, 4.47] },
  { id: "dk", name: "Denmark", parent: "Europe", scope: "country", countryCode: "DK", areaKm2: 42933, recommendedScale: "OneToFive", bbox: [54.56, 8.07, 57.75, 15.19], center: [56.26, 9.5] },
  { id: "pt", name: "Portugal", parent: "Europe", scope: "country", countryCode: "PT", areaKm2: 92212, recommendedScale: "OneToTen", bbox: [36.96, -9.5, 42.15, -6.19], center: [39.5, -8.0] },
  { id: "cz", name: "Czechia", parent: "Europe", scope: "country", countryCode: "CZ", areaKm2: 78871, recommendedScale: "OneToTen", bbox: [48.55, 12.09, 51.06, 18.86], center: [49.82, 15.47] },
  { id: "gr", name: "Greece", parent: "Europe", scope: "country", countryCode: "GR", areaKm2: 131957, recommendedScale: "OneToTen", bbox: [34.8, 19.37, 41.75, 28.25], center: [39.07, 21.82] },
  { id: "ua", name: "Ukraine", parent: "Europe", scope: "country", countryCode: "UA", areaKm2: 603550, recommendedScale: "OneToNineteen", bbox: [44.39, 22.14, 52.38, 40.23], center: [48.38, 31.17] },
  { id: "tr", name: "Turkey", parent: "Europe / Asia", scope: "country", countryCode: "TR", areaKm2: 783562, recommendedScale: "OneToNineteen", bbox: [35.82, 26.04, 42.11, 44.82], center: [39.0, 35.24] },
  { id: "ru", name: "Russia", parent: "Europe / Asia", scope: "country", countryCode: "RU", areaKm2: 17098246, recommendedScale: "OneToOneHundred", bbox: [41.15, -180.0, 81.25, 180.0], center: [62.0, 100.0] },
  { id: "gl", name: "Greenland", parent: "North America", scope: "country", countryCode: "GL", areaKm2: 2166086, recommendedScale: "OneToFifty", bbox: [60.0, -73.3, 83.65, -12.2], center: [72.0, -42.0] },
  { id: "li", name: "Liechtenstein", parent: "Europe", scope: "country", countryCode: "LI", areaKm2: 160, recommendedScale: "OneToFive", bbox: [47.048, 9.471, 47.271, 9.636], center: [47.16, 9.555] },
  { id: "lu", name: "Luxembourg", parent: "Europe", scope: "country", countryCode: "LU", areaKm2: 2586, recommendedScale: "OneToFive", bbox: [49.448, 5.735, 50.183, 6.531], center: [49.815, 6.13] },
  { id: "mt", name: "Malta", parent: "Europe", scope: "country", countryCode: "MT", areaKm2: 316, recommendedScale: "OneToFive", bbox: [35.806, 14.183, 36.082, 14.576], center: [35.937, 14.375] },
  { id: "ad", name: "Andorra", parent: "Europe", scope: "country", countryCode: "AD", areaKm2: 468, recommendedScale: "OneToFive", bbox: [42.428, 1.413, 42.656, 1.786], center: [42.542, 1.598] },
  { id: "mc", name: "Monaco", parent: "Europe", scope: "country", countryCode: "MC", areaKm2: 2, recommendedScale: "OneToOne", bbox: [43.724, 7.409, 43.752, 7.440], center: [43.738, 7.424] },
  { id: "jp", name: "Japan", parent: "Asia", scope: "country", countryCode: "JP", areaKm2: 377975, recommendedScale: "OneToNineteen", bbox: [30.2, 129.5, 45.52, 145.82], center: [36.2, 138.25] },
  { id: "kr", name: "South Korea", parent: "Asia", scope: "country", countryCode: "KR", areaKm2: 100210, recommendedScale: "OneToTen", bbox: [33.1, 125.0, 38.61, 130.9], center: [36.5, 127.8] },
  { id: "kp", name: "North Korea", parent: "Asia", scope: "country", countryCode: "KP", areaKm2: 120540, recommendedScale: "OneToTen", bbox: [37.67, 124.2, 43.01, 130.67], center: [40.0, 127.0] },
  { id: "cn", name: "China", parent: "Asia", scope: "country", countryCode: "CN", areaKm2: 9596961, recommendedScale: "OneToFifty", bbox: [18.16, 73.5, 53.56, 134.77], center: [35.86, 104.19] },
  { id: "in", name: "India", parent: "Asia", scope: "country", countryCode: "IN", areaKm2: 3287263, recommendedScale: "OneToFifty", bbox: [6.75, 68.16, 35.51, 97.4], center: [22.5, 79.0] },
  { id: "sg", name: "Singapore", parent: "Asia", scope: "country", countryCode: "SG", areaKm2: 734, recommendedScale: "OneToOne", bbox: [1.26, 103.65, 1.45, 104.0], center: [1.3521, 103.8198] },
  { id: "us", name: "United States", parent: "North America", scope: "country", countryCode: "US", areaKm2: 9833517, recommendedScale: "OneToFifty", bbox: [18.92, -171.79, 71.36, -66.95], center: [39.83, -98.58] },
  { id: "ca", name: "Canada", parent: "North America", scope: "country", countryCode: "CA", areaKm2: 9984670, recommendedScale: "OneToFifty", bbox: [41.68, -141.0, 83.23, -52.65], center: [62.0, -96.0] },
  { id: "mx", name: "Mexico", parent: "North America", scope: "country", countryCode: "MX", areaKm2: 1964375, recommendedScale: "OneToFifty", bbox: [14.53, -118.4, 32.72, -86.71], center: [23.63, -102.55] },
  { id: "au", name: "Australia", parent: "Oceania", scope: "country", countryCode: "AU", areaKm2: 7692024, recommendedScale: "OneToFifty", bbox: [-43.63, 113.34, -10.67, 153.64], center: [-25.27, 133.78] },
  { id: "nz", name: "New Zealand", parent: "Oceania", scope: "country", countryCode: "NZ", areaKm2: 268021, recommendedScale: "OneToNineteen", bbox: [-47.29, 166.43, -34.39, 178.57], center: [-40.9, 174.89] },
  { id: "br", name: "Brazil", parent: "South America", scope: "country", countryCode: "BR", areaKm2: 8515767, recommendedScale: "OneToFifty", bbox: [-33.75, -73.99, 5.27, -34.79], center: [-14.24, -51.93] },
  { id: "ar", name: "Argentina", parent: "South America", scope: "country", countryCode: "AR", areaKm2: 2780400, recommendedScale: "OneToFifty", bbox: [-55.06, -73.56, -21.78, -53.64], center: [-38.42, -63.62] },
  { id: "za", name: "South Africa", parent: "Africa", scope: "country", countryCode: "ZA", areaKm2: 1221037, recommendedScale: "OneToNineteen", bbox: [-34.84, 16.45, -22.13, 32.89], center: [-30.56, 22.94] },
  { id: "eg", name: "Egypt", parent: "Africa", scope: "country", countryCode: "EG", areaKm2: 1002450, recommendedScale: "OneToNineteen", bbox: [22.0, 24.7, 31.67, 36.9], center: [26.82, 30.8] },

  // Regions (auto-hydrate exact OSM administrative borders via /api/atlas/boundary on selection)
  { id: "swiss_alps", name: "Swiss Alps", parent: "Switzerland", scope: "region", countryCode: "CH", areaKm2: 24500, recommendedScale: "OneToFive", bbox: [46.0, 7.0, 47.2, 9.8], center: [46.6, 8.4] },
  { id: "bavaria", name: "Bavaria", parent: "Germany", scope: "region", countryCode: "DE", areaKm2: 70550, recommendedScale: "OneToFive", bbox: [47.27, 8.98, 50.56, 13.84], center: [48.79, 11.49] },
  { id: "scottish_highlands", name: "Scottish Highlands", parent: "United Kingdom", scope: "region", countryCode: "GB", areaKm2: 25657, recommendedScale: "OneToFive", bbox: [56.5, -6.4, 58.65, -3.0], center: [57.48, -4.22] },
  { id: "tuscany", name: "Tuscany", parent: "Italy", scope: "region", countryCode: "IT", areaKm2: 22987, recommendedScale: "OneToFive", bbox: [42.24, 9.68, 44.47, 12.37], center: [43.45, 11.15] },
  { id: "norwegian_fjords", name: "Vestland", parent: "Norway", scope: "region", countryCode: "NO", areaKm2: 33871, recommendedScale: "OneToFive", bbox: [59.8, 5.0, 62.6, 7.9], center: [61.2, 6.5] },
  { id: "hokkaido", name: "Hokkaido", parent: "Japan", scope: "region", countryCode: "JP", areaKm2: 83424, recommendedScale: "OneToFive", bbox: [41.35, 139.33, 45.52, 145.82], center: [43.22, 142.86] },
  { id: "california", name: "California", parent: "United States", scope: "region", countryCode: "US", areaKm2: 423970, recommendedScale: "OneToNineteen", bbox: [32.53, -124.41, 42.01, -114.13], center: [36.78, -119.42] },
  { id: "ile_de_france", name: "Île-de-France", parent: "France", scope: "region", countryCode: "FR", areaKm2: 12012, recommendedScale: "OneToFive", bbox: [48.12, 1.45, 49.24, 3.56], center: [48.85, 2.35] },
  { id: "jeju", name: "Jeju Island", parent: "South Korea", scope: "region", countryCode: "KR", areaKm2: 1849, recommendedScale: "OneToFive", bbox: [33.19, 126.14, 33.57, 126.97], center: [33.38, 126.55] },

  // Cities (auto-hydrate exact OSM municipal borders via /api/atlas/boundary on selection)
  { id: "berlin", name: "Berlin", parent: "Germany", scope: "city", countryCode: "DE", areaKm2: 891, recommendedScale: "OneToOne", bbox: [52.34, 13.09, 52.68, 13.76], center: [52.52, 13.405] },
  { id: "zurich", name: "Zurich", parent: "Switzerland", scope: "city", countryCode: "CH", areaKm2: 88, recommendedScale: "OneToOne", bbox: [47.32, 8.45, 47.43, 8.63], center: [47.3769, 8.5417] },
  { id: "new_york", name: "New York", parent: "United States", scope: "city", countryCode: "US", areaKm2: 783, recommendedScale: "OneToOne", bbox: [40.48, -74.26, 40.92, -73.7], center: [40.7128, -74.006] },
  { id: "tokyo", name: "Tokyo", parent: "Japan", scope: "city", countryCode: "JP", areaKm2: 2194, recommendedScale: "OneToOne", bbox: [35.53, 139.56, 35.82, 139.92], center: [35.6762, 139.6503] },
  { id: "san_francisco", name: "San Francisco", parent: "United States", scope: "city", countryCode: "US", areaKm2: 121, recommendedScale: "OneToOne", bbox: [37.70, -122.52, 37.82, -122.35], center: [37.7749, -122.4194] },
  { id: "london", name: "London", parent: "United Kingdom", scope: "city", countryCode: "GB", areaKm2: 1572, recommendedScale: "OneToOne", bbox: [51.35, -0.35, 51.67, 0.22], center: [51.5074, -0.1278] },
  { id: "paris", name: "Paris", parent: "France", scope: "city", countryCode: "FR", areaKm2: 105, recommendedScale: "OneToOne", bbox: [48.81, 2.22, 48.91, 2.47], center: [48.8566, 2.3522] },
  { id: "seoul", name: "Seoul", parent: "South Korea", scope: "city", countryCode: "KR", areaKm2: 605, recommendedScale: "OneToOne", bbox: [37.54, 126.95, 37.59, 127.01], center: [37.5665, 126.9780] },
  { id: "busan", name: "Busan", parent: "South Korea", scope: "city", countryCode: "KR", areaKm2: 770, recommendedScale: "OneToOne", bbox: [35.08, 129.01, 35.16, 129.10], center: [35.1796, 129.0756] },
  { id: "pyongyang", name: "Pyongyang", parent: "North Korea", scope: "city", countryCode: "KP", areaKm2: 3194, recommendedScale: "OneToOne", bbox: [39.01, 125.73, 39.06, 125.79], center: [39.0392, 125.7625] },
  { id: "beijing", name: "Beijing", parent: "China", scope: "city", countryCode: "CN", areaKm2: 16410, recommendedScale: "OneToOne", bbox: [39.88, 116.36, 39.94, 116.43], center: [39.9042, 116.4074] },
  { id: "shanghai", name: "Shanghai", parent: "China", scope: "city", countryCode: "CN", areaKm2: 6340, recommendedScale: "OneToOne", bbox: [31.21, 121.45, 31.26, 121.51], center: [31.2304, 121.4737] },
  { id: "hong_kong", name: "Hong Kong", parent: "China", scope: "city", countryCode: "HK", areaKm2: 1114, recommendedScale: "OneToOne", bbox: [22.19, 113.84, 22.56, 114.34], center: [22.3193, 114.1694] },
];

/** Hydrate built-in continents & countries immediately with real offline Natural Earth GeoJSON polygons,
 *  and standardize every preset to ETS2/ATS 1:19 real-world scale (`OneToNineteen`). */
export const ATLAS_PLACES: AtlasPlace[] = RAW_ATLAS_PLACES.map((raw) => {
  const p: AtlasPlace = { ...raw, recommendedScale: "OneToNineteen" };
  if (p.scope === "continent") {
    const cb = getContinentBoundary(p.id);
    if (cb) {
      return { ...p, bbox: cb.bbox, geojson: cb.geojson };
    }
  } else if (p.scope === "country" && p.countryCode) {
    const cb = getCountryBoundary(p.countryCode);
    if (cb) {
      return { ...p, bbox: cb.bbox, geojson: cb.geom };
    }
  } else if (p.id === "hong_kong") {
    const hk = getCountryBoundary("HK");
    if (hk) {
      return { ...p, bbox: hk.bbox, geojson: hk.geom };
    }
  }
  return p;
});

export function mergePlaceBboxes(places: AtlasPlace[]): {
  bbox: [number, number, number, number];
  center: [number, number];
  name: string;
  countryCodes: string[];
  geojson?: unknown;
} {
  if (places.length === 0) {
    return {
      bbox: [47.32, 8.45, 47.43, 8.63],
      center: [47.3769, 8.5417],
      name: "Zurich",
      countryCodes: ["CH"],
    };
  }
  if (places.length === 1) {
    const p = places[0];
    return {
      bbox: p.bbox,
      center: p.center,
      name: p.name,
      countryCodes: p.countryCode ? [p.countryCode] : [],
      geojson: p.geojson,
    };
  }
  let south = 90;
  let west = 180;
  let north = -90;
  let east = -180;
  const codes = new Set<string>();
  const geoms: unknown[] = [];
  for (const p of places) {
    south = Math.min(south, p.bbox[0]);
    west = Math.min(west, p.bbox[1]);
    north = Math.max(north, p.bbox[2]);
    east = Math.max(east, p.bbox[3]);
    if (p.countryCode) codes.add(p.countryCode);
    if (p.geojson) {
      geoms.push(p.geojson);
    } else {
      const [ps, pw, pn, pe] = p.bbox;
      geoms.push({
        type: "Polygon",
        coordinates: [
          [
            [pw, ps],
            [pe, ps],
            [pe, pn],
            [pw, pn],
            [pw, ps],
          ],
        ],
      });
    }
  }
  return {
    bbox: [south, west, north, east],
    center: [(south + north) * 0.5, (west + east) * 0.5],
    name: places.map((p) => p.name).join(" + "),
    countryCodes: Array.from(codes),
    geojson: mergeGeoJsonBoundaries(geoms) ?? undefined,
  };
}

export function scaleDivisor(scale: ScaleMode): number {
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

export function computeSectorGrid(
  bbox: [number, number, number, number],
  scale: ScaleMode
) {
  const [south, west, north, east] = bbox;
  const latMid = (south + north) * 0.5;
  const div = scaleDivisor(scale);
  const widthKm =
    (Math.abs(east - west) * 111.32 * Math.max(Math.cos((latMid * Math.PI) / 180), 0.1)) / div;
  const heightKm = (Math.abs(north - south) * 111.32) / div;
  const cols = Math.max(1, Math.ceil(widthKm / 4));
  const rows = Math.max(1, Math.ceil(heightKm / 4));
  return {
    widthKm,
    heightKm,
    cols,
    rows,
    totalSectors: cols * rows,
  };
}
