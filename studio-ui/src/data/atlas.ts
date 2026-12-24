import type { ScaleMode } from "../api";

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

export const ATLAS_PLACES: AtlasPlace[] = [
  // Continents & Regional Earth Preview
  { id: "earth", name: "Earth — Regional Preview", scope: "continent", areaKm2: 148940000, recommendedScale: "OneToNineteen", bbox: [-56.0, -179.9, 72.0, 179.9], center: [20.0, 10.0] },
  { id: "europe", name: "Europe", scope: "continent", areaKm2: 10180000, recommendedScale: "OneToNineteen", bbox: [35.0, -10.5, 71.0, 40.0], center: [51.0, 14.0] },
  { id: "north_america", name: "North America", scope: "continent", areaKm2: 24709000, recommendedScale: "OneToNineteen", bbox: [15.0, -168.0, 72.0, -52.0], center: [44.0, -100.0] },
  { id: "asia", name: "Asia", scope: "continent", areaKm2: 44579000, recommendedScale: "OneToNineteen", bbox: [1.0, 26.0, 77.0, 170.0], center: [36.0, 98.0] },
  { id: "south_america", name: "South America", scope: "continent", areaKm2: 17840000, recommendedScale: "OneToNineteen", bbox: [-56.0, -82.0, 13.0, -34.0], center: [-15.0, -58.0] },
  { id: "africa", name: "Africa", scope: "continent", areaKm2: 30370000, recommendedScale: "OneToNineteen", bbox: [-35.0, -18.0, 37.5, 51.5], center: [2.0, 20.0] },
  { id: "oceania", name: "Oceania", scope: "continent", areaKm2: 8525989, recommendedScale: "OneToNineteen", bbox: [-47.5, 112.0, -10.0, 179.0], center: [-25.0, 135.0] },

  // Countries
  { id: "de", name: "Germany", parent: "Europe", scope: "country", countryCode: "DE", areaKm2: 357588, recommendedScale: "OneToTen", bbox: [47.27, 5.87, 55.06, 15.04], center: [51.16, 10.45] },
  { id: "fr", name: "France", parent: "Europe", scope: "country", countryCode: "FR", areaKm2: 551695, recommendedScale: "OneToTen", bbox: [41.33, -5.14, 51.09, 9.56], center: [46.23, 2.21] },
  { id: "ch", name: "Switzerland", parent: "Europe", scope: "country", countryCode: "CH", areaKm2: 41285, recommendedScale: "OneToFive", bbox: [45.82, 5.96, 47.81, 10.49], center: [46.82, 8.23] },
  { id: "it", name: "Italy", parent: "Europe", scope: "country", countryCode: "IT", areaKm2: 301340, recommendedScale: "OneToTen", bbox: [36.65, 6.63, 47.09, 18.52], center: [41.87, 12.57] },
  { id: "es", name: "Spain", parent: "Europe", scope: "country", countryCode: "ES", areaKm2: 505990, recommendedScale: "OneToTen", bbox: [36.0, -9.3, 43.79, 3.33], center: [40.46, -3.75] },
  { id: "uk", name: "United Kingdom", parent: "Europe", scope: "country", countryCode: "GB", areaKm2: 243610, recommendedScale: "OneToTen", bbox: [49.96, -8.18, 60.85, 1.76], center: [54.5, -2.5] },
  { id: "no", name: "Norway", parent: "Europe", scope: "country", countryCode: "NO", areaKm2: 385207, recommendedScale: "OneToTen", bbox: [57.96, 4.5, 71.18, 31.17], center: [62.5, 9.5] },
  { id: "se", name: "Sweden", parent: "Europe", scope: "country", countryCode: "SE", areaKm2: 450295, recommendedScale: "OneToTen", bbox: [55.34, 11.11, 69.06, 24.17], center: [60.13, 18.64] },
  { id: "pl", name: "Poland", parent: "Europe", scope: "country", countryCode: "PL", areaKm2: 312696, recommendedScale: "OneToTen", bbox: [49.0, 14.12, 54.84, 24.15], center: [51.92, 19.15] },
  { id: "at", name: "Austria", parent: "Europe", scope: "country", countryCode: "AT", areaKm2: 83871, recommendedScale: "OneToFive", bbox: [46.37, 9.53, 49.02, 17.16], center: [47.52, 14.55] },
  { id: "nl", name: "Netherlands", parent: "Europe", scope: "country", countryCode: "NL", areaKm2: 41850, recommendedScale: "OneToFive", bbox: [50.75, 3.36, 53.55, 7.23], center: [52.13, 5.29] },
  { id: "li", name: "Liechtenstein", parent: "Europe", scope: "country", countryCode: "LI", areaKm2: 160, recommendedScale: "OneToFive", bbox: [47.048, 9.471, 47.271, 9.636], center: [47.16, 9.555] },
  { id: "lu", name: "Luxembourg", parent: "Europe", scope: "country", countryCode: "LU", areaKm2: 2586, recommendedScale: "OneToTen", bbox: [49.448, 5.735, 50.183, 6.531], center: [49.815, 6.13] },
  { id: "mt", name: "Malta", parent: "Europe", scope: "country", countryCode: "MT", areaKm2: 316, recommendedScale: "OneToFive", bbox: [35.806, 14.183, 36.082, 14.576], center: [35.937, 14.375] },
  { id: "ad", name: "Andorra", parent: "Europe", scope: "country", countryCode: "AD", areaKm2: 468, recommendedScale: "OneToFive", bbox: [42.428, 1.413, 42.656, 1.786], center: [42.542, 1.598] },
  { id: "mc", name: "Monaco", parent: "Europe", scope: "country", countryCode: "MC", areaKm2: 2, recommendedScale: "OneToOne", bbox: [43.724, 7.409, 43.752, 7.440], center: [43.738, 7.424] },
  { id: "jp", name: "Japan", parent: "Asia", scope: "country", countryCode: "JP", areaKm2: 377975, recommendedScale: "OneToTen", bbox: [30.2, 129.5, 45.52, 145.82], center: [36.2, 138.25] },
  { id: "kr", name: "South Korea", parent: "Asia", scope: "country", countryCode: "KR", areaKm2: 100210, recommendedScale: "OneToFive", bbox: [33.1, 125.0, 38.61, 130.9], center: [36.5, 127.8] },
  { id: "kp", name: "North Korea", parent: "Asia", scope: "country", countryCode: "KP", areaKm2: 120540, recommendedScale: "OneToFive", bbox: [37.67, 124.2, 43.01, 130.67], center: [40.0, 127.0] },
  { id: "cn", name: "China", parent: "Asia", scope: "country", countryCode: "CN", areaKm2: 9596961, recommendedScale: "OneToNineteen", bbox: [18.16, 73.5, 53.56, 134.77], center: [35.86, 104.19] },
  { id: "us", name: "United States", parent: "North America", scope: "country", countryCode: "US", areaKm2: 9833517, recommendedScale: "OneToNineteen", bbox: [24.52, -124.73, 49.38, -66.95], center: [39.83, -98.58] },
  { id: "ca", name: "Canada", parent: "North America", scope: "country", countryCode: "CA", areaKm2: 9984670, recommendedScale: "OneToNineteen", bbox: [41.68, -141.0, 70.0, -52.62], center: [56.13, -106.35] },
  { id: "au", name: "Australia", parent: "Oceania", scope: "country", countryCode: "AU", areaKm2: 7692024, recommendedScale: "OneToNineteen", bbox: [-43.63, 113.34, -10.67, 153.64], center: [-25.27, 133.78] },
  { id: "br", name: "Brazil", parent: "South America", scope: "country", countryCode: "BR", areaKm2: 8515767, recommendedScale: "OneToNineteen", bbox: [-33.75, -73.99, 5.27, -34.79], center: [-14.24, -51.93] },

  // Regions
  { id: "swiss_alps", name: "Swiss Alps", parent: "Switzerland", scope: "region", areaKm2: 24500, recommendedScale: "OneToFive", bbox: [46.0, 7.0, 47.2, 9.8], center: [46.6, 8.4] },
  { id: "bavaria", name: "Bavaria", parent: "Germany", scope: "region", areaKm2: 70550, recommendedScale: "OneToFive", bbox: [47.27, 8.98, 50.56, 13.84], center: [48.79, 11.49] },
  { id: "scottish_highlands", name: "Scottish Highlands", parent: "United Kingdom", scope: "region", areaKm2: 25657, recommendedScale: "OneToFive", bbox: [56.5, -6.4, 58.65, -3.0], center: [57.48, -4.22] },
  { id: "tuscany", name: "Tuscany", parent: "Italy", scope: "region", areaKm2: 22987, recommendedScale: "OneToFive", bbox: [42.24, 9.68, 44.47, 12.37], center: [43.45, 11.15] },
  { id: "norwegian_fjords", name: "Norwegian Fjords", parent: "Norway", scope: "region", areaKm2: 32000, recommendedScale: "OneToFive", bbox: [59.8, 5.0, 62.6, 7.9], center: [61.2, 6.5] },
  { id: "hokkaido", name: "Hokkaido", parent: "Japan", scope: "region", areaKm2: 83424, recommendedScale: "OneToFive", bbox: [41.35, 139.33, 45.52, 145.82], center: [43.22, 142.86] },
  { id: "california_coast", name: "California Coast", parent: "United States", scope: "region", areaKm2: 45000, recommendedScale: "OneToFive", bbox: [34.4, -123.0, 38.5, -120.5], center: [36.6, -121.8] },
  { id: "ile_de_france", name: "Île-de-France", parent: "France", scope: "region", areaKm2: 12012, recommendedScale: "OneToOne", bbox: [48.12, 1.45, 49.24, 3.56], center: [48.85, 2.35] },
  { id: "jeju", name: "Jeju Island", parent: "South Korea", scope: "region", areaKm2: 1849, recommendedScale: "OneToFive", bbox: [33.19, 126.14, 33.57, 126.97], center: [33.38, 126.55] },

  // Cities
  { id: "berlin", name: "Berlin", parent: "Germany", scope: "city", areaKm2: 891, recommendedScale: "OneToOne", bbox: [52.34, 13.09, 52.68, 13.76], center: [52.52, 13.405] },
  { id: "zurich", name: "Zurich", parent: "Switzerland", scope: "city", areaKm2: 88, recommendedScale: "OneToOne", bbox: [47.32, 8.45, 47.43, 8.63], center: [47.3769, 8.5417] },
  { id: "tokyo", name: "Tokyo", parent: "Japan", scope: "city", areaKm2: 2194, recommendedScale: "OneToOne", bbox: [35.53, 139.56, 35.82, 139.92], center: [35.6762, 139.6503] },
  { id: "san_francisco", name: "San Francisco", parent: "United States", scope: "city", areaKm2: 121, recommendedScale: "OneToOne", bbox: [37.70, -122.52, 37.82, -122.35], center: [37.7749, -122.4194] },
  { id: "london", name: "London", parent: "United Kingdom", scope: "city", areaKm2: 1572, recommendedScale: "OneToOne", bbox: [51.35, -0.35, 51.67, 0.22], center: [51.5074, -0.1278] },
  { id: "paris", name: "Paris", parent: "France", scope: "city", areaKm2: 105, recommendedScale: "OneToOne", bbox: [48.81, 2.22, 48.91, 2.47], center: [48.8566, 2.3522] },
  { id: "seoul", name: "Seoul", parent: "South Korea", scope: "city", areaKm2: 605, recommendedScale: "OneToOne", bbox: [37.54, 126.95, 37.59, 127.01], center: [37.5665, 126.9780] },
  { id: "busan", name: "Busan", parent: "South Korea", scope: "city", areaKm2: 770, recommendedScale: "OneToOne", bbox: [35.08, 129.01, 35.16, 129.10], center: [35.1796, 129.0756] },
  { id: "pyongyang", name: "Pyongyang", parent: "North Korea", scope: "city", areaKm2: 3194, recommendedScale: "OneToOne", bbox: [39.01, 125.73, 39.06, 125.79], center: [39.0392, 125.7625] },
  { id: "beijing", name: "Beijing", parent: "China", scope: "city", areaKm2: 16410, recommendedScale: "OneToOne", bbox: [39.88, 116.36, 39.94, 116.43], center: [39.9042, 116.4074] },
  { id: "shanghai", name: "Shanghai", parent: "China", scope: "city", areaKm2: 6340, recommendedScale: "OneToOne", bbox: [31.21, 121.45, 31.26, 121.51], center: [31.2304, 121.4737] },
  { id: "hong_kong", name: "Hong Kong", parent: "China", scope: "city", areaKm2: 1114, recommendedScale: "OneToOne", bbox: [22.26, 114.13, 22.34, 114.21], center: [22.3193, 114.1694] },
];

export function mergePlaceBboxes(places: AtlasPlace[]): {
  bbox: [number, number, number, number];
  center: [number, number];
  name: string;
  countryCodes: string[];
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
    };
  }
  let south = 90;
  let west = 180;
  let north = -90;
  let east = -180;
  const codes = new Set<string>();
  for (const p of places) {
    south = Math.min(south, p.bbox[0]);
    west = Math.min(west, p.bbox[1]);
    north = Math.max(north, p.bbox[2]);
    east = Math.max(east, p.bbox[3]);
    if (p.countryCode) codes.add(p.countryCode);
  }
  return {
    bbox: [south, west, north, east],
    center: [(south + north) * 0.5, (west + east) * 0.5],
    name: places.map((p) => p.name).join(" + "),
    countryCodes: Array.from(codes),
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
