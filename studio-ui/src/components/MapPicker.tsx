import { useEffect, useRef, useState } from "react";
import maplibregl from "maplibre-gl";
import { Crosshair, Minus, Plus } from "@phosphor-icons/react";
import type { ScaleMode } from "../api";
import { computeSectorGrid, scaleDivisor } from "../data/atlas";
import { computeGridSlice } from "../utils";

export type BasemapStyleId = "fiord" | "dark" | "positron" | "liberty";

interface MapPickerProps {
  bbox: [number, number, number, number];
  center: [number, number];
  scale: ScaleMode;
  maxTiles: number;
  geojson?: unknown;
  theme: "dark" | "light";
  leftHudOpen: boolean;
  rightHudOpen: boolean;
  onMapClick: (lat: number, lon: number) => void;
}

const BASEMAP_OPTIONS: { id: BasemapStyleId; label: string; url: string }[] = [
  { id: "fiord", label: "Fiord", url: "https://tiles.openfreemap.org/styles/fiord" },
  { id: "dark", label: "Obsidian", url: "https://tiles.openfreemap.org/styles/dark" },
  { id: "positron", label: "Light", url: "https://tiles.openfreemap.org/styles/positron" },
  { id: "liberty", label: "Atlas", url: "https://tiles.openfreemap.org/styles/liberty" },
];

function makeOfflineFallbackStyle(theme: "dark" | "light"): maplibregl.StyleSpecification {
  return {
    version: 8,
    sources: {},
    layers: [
      {
        id: "offline-bg",
        type: "background",
        paint: {
          "background-color": theme === "dark" ? "#080d14" : "#e9eff5",
        },
      },
    ],
  };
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
  const startLat = takeRows < rows ? latMid - gridSpanLat * 0.5 : south;
  const startLon = takeCols < cols ? lonMid - gridSpanLon * 0.5 : west;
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

function getOverlayColors(styleId: BasemapStyleId) {
  const isLightMap = styleId === "positron" || styleId === "liberty";
  return {
    accent: isLightMap ? "#0f766e" : "#2dd4bf",
    glow: isLightMap ? "#14b8a6" : "#5eead4",
    gridLine: isLightMap ? "#0f172a" : "#e2e8f0",
    fillOpacity: isLightMap ? 0.14 : 0.11,
    gridFillOpacity: isLightMap ? 0.08 : 0.09,
  };
}

export default function MapPicker({
  bbox,
  center,
  scale,
  maxTiles,
  geojson,
  theme,
  leftHudOpen,
  rightHudOpen,
  onMapClick,
}: MapPickerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const coordsPillRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const loadedRef = useRef(false);
  const hasFittedInitialRef = useRef(false);
  const fallbackAppliedRef = useRef(false);
  const [basemap, setBasemap] = useState<BasemapStyleId>(
    theme === "dark" ? "fiord" : "positron"
  );
  const userPickedBasemapRef = useRef(false);

  const latestPropsRef = useRef({
    bbox,
    scale,
    maxTiles,
    geojson,
    basemap,
    theme,
    leftHudOpen,
    rightHudOpen,
    onMapClick,
  });
  latestPropsRef.current = {
    bbox,
    scale,
    maxTiles,
    geojson,
    basemap,
    theme,
    leftHudOpen,
    rightHudOpen,
    onMapClick,
  };

  // Sync default basemap when switching app theme unless user explicitly chose one
  useEffect(() => {
    if (!userPickedBasemapRef.current) {
      setBasemap(theme === "dark" ? "fiord" : "positron");
    }
  }, [theme]);

  const computePadding = () => ({
    top: 76,
    bottom: 64,
    left: latestPropsRef.current.leftHudOpen ? 356 : 48,
    right: latestPropsRef.current.rightHudOpen ? 356 : 48,
  });

  const installOverlays = (map: maplibregl.Map) => {
    const {
      bbox: b,
      scale: s,
      maxTiles: mt,
      geojson: g,
      basemap: bm,
    } = latestPropsRef.current;
    const palette = getOverlayColors(bm);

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
          "fill-color": palette.accent,
          "fill-opacity": palette.fillOpacity,
        },
      });
      map.addLayer({
        id: "wf-boundary-glow",
        type: "line",
        source: "wf-boundary",
        paint: {
          "line-color": palette.glow,
          "line-width": 7,
          "line-blur": 5,
          "line-opacity": 0.32,
        },
      });
      map.addLayer({
        id: "wf-boundary-line",
        type: "line",
        source: "wf-boundary",
        paint: {
          "line-color": palette.accent,
          "line-width": 2.25,
        },
      });
    }

    if (!map.getSource("wf-grid")) {
      map.addSource("wf-grid", {
        type: "geojson",
        data: makeSectorGridGeoJson(b, s, mt) as never,
      });
      map.addLayer({
        id: "wf-grid-fill",
        type: "fill",
        source: "wf-grid",
        paint: {
          "fill-color": palette.accent,
          "fill-opacity": palette.gridFillOpacity,
        },
      });
      map.addLayer({
        id: "wf-grid-line",
        type: "line",
        source: "wf-grid",
        paint: {
          "line-color": palette.gridLine,
          "line-width": 1.0,
          "line-opacity": 0.55,
          "line-dasharray": [3, 2],
        },
      });
    }
  };

  useEffect(() => {
    if (!containerRef.current || mapRef.current) return;

    const initialStyle =
      BASEMAP_OPTIONS.find((b) => b.id === latestPropsRef.current.basemap)?.url ??
      BASEMAP_OPTIONS[0].url;

    const map = new maplibregl.Map({
      container: containerRef.current,
      style: initialStyle,
      center: [center[1], center[0]],
      zoom: 5,
      attributionControl: { compact: true },
    });

    map.on("style.load", () => {
      loadedRef.current = true;
      installOverlays(map);
      if (!hasFittedInitialRef.current) {
        hasFittedInitialRef.current = true;
        const [south, west, north, east] = latestPropsRef.current.bbox;
        map.fitBounds(
          [
            [west, south],
            [east, north],
          ],
          { padding: computePadding(), duration: 0 }
        );
      }
    });

    map.on("error", () => {
      if (!fallbackAppliedRef.current && !loadedRef.current) {
        fallbackAppliedRef.current = true;
        map.setStyle(makeOfflineFallbackStyle(latestPropsRef.current.theme));
      }
    });

    map.on("mousemove", (e) => {
      const el = coordsPillRef.current;
      if (!el) return;
      const lat = e.lngLat.lat;
      const lon = e.lngLat.lng;
      const latDir = lat >= 0 ? "N" : "S";
      const lonDir = lon >= 0 ? "E" : "W";
      el.textContent = `${Math.abs(lat).toFixed(4)}°${latDir}  ·  ${Math.abs(lon).toFixed(4)}°${lonDir}  ·  Click map to pick 4×4 km`;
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

  // Switch basemap live
  const firstStyleRenderRef = useRef(true);
  useEffect(() => {
    if (firstStyleRenderRef.current) {
      firstStyleRenderRef.current = false;
      return;
    }
    const map = mapRef.current;
    if (!map) return;
    const styleUrl = BASEMAP_OPTIONS.find((b) => b.id === basemap)?.url;
    if (!styleUrl) return;
    fallbackAppliedRef.current = false;
    loadedRef.current = false;
    map.setStyle(styleUrl, { diff: false });
  }, [basemap]);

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
      { padding: computePadding(), duration: 600 }
    );
  }, [bbox, scale, maxTiles, geojson]);

  const handleFitSelection = () => {
    const map = mapRef.current;
    if (!map) return;
    const [south, west, north, east] = bbox;
    map.fitBounds(
      [
        [west, south],
        [east, north],
      ],
      { padding: computePadding(), duration: 450 }
    );
  };

  return (
    <div className="viewport">
      <div className="viewport-controls" role="toolbar" aria-label="Map controls">
        {BASEMAP_OPTIONS.map((opt) => (
          <button
            key={opt.id}
            type="button"
            aria-pressed={basemap === opt.id}
            className={`ctrl-btn ${basemap === opt.id ? "active" : ""}`}
            onClick={() => {
              userPickedBasemapRef.current = true;
              setBasemap(opt.id);
            }}
          >
            {opt.label}
          </button>
        ))}
        <span className="ctrl-divider" aria-hidden="true" />
        <button
          type="button"
          className="ctrl-btn"
          title="Zoom in"
          aria-label="Zoom in"
          onClick={() => mapRef.current?.zoomIn({ duration: 220 })}
        >
          <Plus size={14} weight="bold" />
        </button>
        <button
          type="button"
          className="ctrl-btn"
          title="Zoom out"
          aria-label="Zoom out"
          onClick={() => mapRef.current?.zoomOut({ duration: 220 })}
        >
          <Minus size={14} weight="bold" />
        </button>
        <button
          type="button"
          className="ctrl-btn"
          title="Center on selection"
          aria-label="Center on selection"
          onClick={handleFitSelection}
        >
          <Crosshair size={14} />
          Fit
        </button>
      </div>

      <div ref={containerRef} className="viewport" />

      <div ref={coordsPillRef} className="map-coords-pill">
        {`${Math.abs(center[0]).toFixed(4)}°${center[0] >= 0 ? "N" : "S"}  ·  ${Math.abs(center[1]).toFixed(4)}°${center[1] >= 0 ? "E" : "W"}  ·  Click map to pick 4×4 km`}
      </div>
    </div>
  );
}
