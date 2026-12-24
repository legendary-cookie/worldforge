import { useEffect, useRef } from "react";
import maplibregl from "maplibre-gl";
import type { ScaleMode } from "../api";
import { computeSectorGrid, scaleDivisor } from "../data/atlas";
import { computeGridSlice } from "../utils";

interface MapPickerProps {
  bbox: [number, number, number, number];
  center: [number, number];
  scale: ScaleMode;
  maxTiles: number;
  geojson?: unknown;
  onMapClick: (lat: number, lon: number) => void;
}

const OFFLINE_FALLBACK_STYLE: maplibregl.StyleSpecification = {
  version: 8,
  sources: {},
  layers: [
    {
      id: "offline-bg",
      type: "background",
      paint: { "background-color": "#101614" },
    },
  ],
};

function makeBoundaryGeoJson(
  bbox: [number, number, number, number],
  geojson?: unknown
) {
  if (geojson && typeof geojson === "object") {
    return {
      type: "FeatureCollection" as const,
      features: [
        {
          type: "Feature" as const,
          properties: {},
          geometry: geojson as Record<string, unknown>,
        },
      ],
    };
  }
  const [south, west, north, east] = bbox;
  return {
    type: "FeatureCollection" as const,
    features: [
      {
        type: "Feature" as const,
        properties: {},
        geometry: {
          type: "Polygon" as const,
          coordinates: [
            [
              [west, south],
              [east, south],
              [east, north],
              [west, north],
              [west, south],
            ],
          ],
        },
      },
    ],
  };
}

/**
 * Matches backend's centered budget-capped sector grid (`compute_grid_slice`)
 * so the 2D overlay shows the exact sectors that will be built.
 */
function makeSectorGridGeoJson(
  bbox: [number, number, number, number],
  scale: ScaleMode,
  maxTiles: number
) {
  const [south, west, north, east] = bbox;
  const div = scaleDivisor(scale);
  const { cols, rows } = computeSectorGrid(bbox, scale);
  const [takeCols, takeRows] = computeGridSlice(cols, rows, maxTiles);
  const latMid = (south + north) * 0.5;
  const lonMid = (west + east) * 0.5;
  const degPer4kmLat = (4.0 * div) / 111.32;
  const degPer4kmLon =
    degPer4kmLat / Math.max(Math.cos((latMid * Math.PI) / 180), 0.1);

  const gridSpanLat = Math.min(Math.abs(north - south), takeRows * degPer4kmLat);
  const gridSpanLon = Math.min(Math.abs(east - west), takeCols * degPer4kmLon);
  const startLat =
    takeRows < rows ? latMid - gridSpanLat * 0.5 : south;
  const startLon =
    takeCols < cols ? lonMid - gridSpanLon * 0.5 : west;
  const cellLat = gridSpanLat / takeRows;
  const cellLon = gridSpanLon / takeCols;

  const features: Array<{
    type: "Feature";
    properties: Record<string, never>;
    geometry: { type: "Polygon"; coordinates: number[][][] };
  }> = [];

  for (let r = 0; r < takeRows; r++) {
    const lat = startLat + r * cellLat;
    const lat2 = lat + cellLat;
    for (let c = 0; c < takeCols; c++) {
      const lon = startLon + c * cellLon;
      const lon2 = lon + cellLon;
      features.push({
        type: "Feature",
        properties: {},
        geometry: {
          type: "Polygon",
          coordinates: [
            [
              [lon, lat],
              [lon2, lat],
              [lon2, lat2],
              [lon, lat2],
              [lon, lat],
            ],
          ],
        },
      });
    }
  }

  return {
    type: "FeatureCollection" as const,
    features,
  };
}

export default function MapPicker({
  bbox,
  center,
  scale,
  maxTiles,
  geojson,
  onMapClick,
}: MapPickerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const loadedRef = useRef(false);
  const fallbackAppliedRef = useRef(false);
  const latestPropsRef = useRef({ bbox, scale, maxTiles, geojson, onMapClick });
  latestPropsRef.current = { bbox, scale, maxTiles, geojson, onMapClick };

  useEffect(() => {
    if (!containerRef.current || mapRef.current) return;

    const map = new maplibregl.Map({
      container: containerRef.current,
      style: "https://tiles.openfreemap.org/styles/liberty",
      center: [center[1], center[0]],
      zoom: 5,
    });

    const installOverlays = () => {
      const { bbox: b, scale: s, maxTiles: mt, geojson: g } = latestPropsRef.current;
      if (!map.getSource("wf-boundary")) {
        map.addSource("wf-boundary", {
          type: "geojson",
          data: makeBoundaryGeoJson(b, g) as never,
        });
        map.addLayer({
          id: "wf-boundary-fill",
          type: "fill",
          source: "wf-boundary",
          paint: {
            "fill-color": "#e89b3c",
            "fill-opacity": 0.14,
          },
        });
        map.addLayer({
          id: "wf-boundary-line",
          type: "line",
          source: "wf-boundary",
          paint: {
            "line-color": "#e89b3c",
            "line-width": 2.5,
          },
        });
      }
      if (!map.getSource("wf-grid")) {
        map.addSource("wf-grid", {
          type: "geojson",
          data: makeSectorGridGeoJson(b, s, mt) as never,
        });
        map.addLayer({
          id: "wf-grid-line",
          type: "line",
          source: "wf-grid",
          paint: {
            "line-color": "#eceae4",
            "line-width": 0.9,
            "line-opacity": 0.45,
          },
        });
      }
    };

    map.on("style.load", () => {
      loadedRef.current = true;
      installOverlays();
      const [south, west, north, east] = latestPropsRef.current.bbox;
      map.fitBounds(
        [
          [west, south],
          [east, north],
        ],
        { padding: { top: 80, bottom: 60, left: 340, right: 340 }, duration: 0 }
      );
    });

    map.on("error", () => {
      if (!fallbackAppliedRef.current && !loadedRef.current) {
        fallbackAppliedRef.current = true;
        map.setStyle(OFFLINE_FALLBACK_STYLE);
      }
    });

    map.on("click", (e) => {
      latestPropsRef.current.onMapClick(
        Number(e.lngLat.lat.toFixed(5)),
        Number(e.lngLat.lng.toFixed(5))
      );
    });

    mapRef.current = map;

    return () => {
      loadedRef.current = false;
      map.remove();
      mapRef.current = null;
    };
  }, []);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !loadedRef.current) return;

    const bSrc = map.getSource("wf-boundary") as maplibregl.GeoJSONSource | undefined;
    if (bSrc) {
      bSrc.setData(makeBoundaryGeoJson(bbox, geojson) as never);
    }
    const gSrc = map.getSource("wf-grid") as maplibregl.GeoJSONSource | undefined;
    if (gSrc) {
      gSrc.setData(makeSectorGridGeoJson(bbox, scale, maxTiles) as never);
    }

    const [south, west, north, east] = bbox;
    map.fitBounds(
      [
        [west, south],
        [east, north],
      ],
      { padding: { top: 80, bottom: 60, left: 340, right: 340 }, duration: 650 }
    );
  }, [bbox, scale, maxTiles, geojson]);

  return <div ref={containerRef} className="viewport" />;
}
