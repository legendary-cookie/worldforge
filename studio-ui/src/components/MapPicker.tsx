import { useEffect, useRef } from "react";
import maplibregl from "maplibre-gl";
import type { ScaleMode } from "../api";
import { scaleDivisor } from "../data/atlas";

interface MapPickerProps {
  bbox: [number, number, number, number];
  center: [number, number];
  scale: ScaleMode;
  geojson?: unknown;
  onMapClick: (lat: number, lon: number) => void;
}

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

function makeSectorGridGeoJson(
  bbox: [number, number, number, number],
  scale: ScaleMode
) {
  const [south, west, north, east] = bbox;
  const div = scaleDivisor(scale);
  const latMid = (south + north) * 0.5;
  const degPer4kmLat = (4.0 * div) / 111.32;
  const degPer4kmLon =
    degPer4kmLat / Math.max(Math.cos((latMid * Math.PI) / 180), 0.1);

  const features: Array<{
    type: "Feature";
    properties: Record<string, never>;
    geometry: { type: "Polygon"; coordinates: number[][][] };
  }> = [];

  const maxCells = 64;
  for (let lat = south; lat < north && features.length < maxCells; lat += degPer4kmLat) {
    const lat2 = Math.min(lat + degPer4kmLat, north);
    for (let lon = west; lon < east && features.length < maxCells; lon += degPer4kmLon) {
      const lon2 = Math.min(lon + degPer4kmLon, east);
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
  geojson,
  onMapClick,
}: MapPickerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const loadedRef = useRef(false);

  useEffect(() => {
    if (!containerRef.current || mapRef.current) return;

    const map = new maplibregl.Map({
      container: containerRef.current,
      style: "https://tiles.openfreemap.org/styles/liberty",
      center: [center[1], center[0]],
      zoom: 5,
    });

    map.on("load", () => {
      loadedRef.current = true;
      map.addSource("wf-boundary", {
        type: "geojson",
        data: makeBoundaryGeoJson(bbox, geojson) as never,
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

      map.addSource("wf-grid", {
        type: "geojson",
        data: makeSectorGridGeoJson(bbox, scale) as never,
      });
      map.addLayer({
        id: "wf-grid-line",
        type: "line",
        source: "wf-grid",
        paint: {
          "line-color": "#eceae4",
          "line-width": 0.8,
          "line-opacity": 0.35,
        },
      });

      const [south, west, north, east] = bbox;
      map.fitBounds(
        [
          [west, south],
          [east, north],
        ],
        { padding: { top: 80, bottom: 60, left: 340, right: 340 }, duration: 0 }
      );
    });

    map.on("click", (e) => {
      onMapClick(Number(e.lngLat.lat.toFixed(5)), Number(e.lngLat.lng.toFixed(5)));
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
      gSrc.setData(makeSectorGridGeoJson(bbox, scale) as never);
    }

    const [south, west, north, east] = bbox;
    map.fitBounds(
      [
        [west, south],
        [east, north],
      ],
      { padding: { top: 80, bottom: 60, left: 340, right: 340 }, duration: 650 }
    );
  }, [bbox, scale, geojson]);

  return <div ref={containerRef} className="viewport" />;
}
