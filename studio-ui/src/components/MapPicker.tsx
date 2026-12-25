import { useEffect, useRef, useState } from "react";
import maplibregl from "maplibre-gl";
import { BoundingBox, Crosshair, Minus, Plus } from "@phosphor-icons/react";
import type { ScaleMode } from "../api";
import { computeSectorGrid, scaleDivisor } from "../data/atlas";
import { computeGridSlice, normalizeBbox } from "../utils";

export type BasemapStyleId = "satellite" | "fiord" | "dark" | "positron" | "liberty";

interface MapPickerProps {
  bbox: [number, number, number, number];
  center: [number, number];
  scale: ScaleMode;
  maxTiles: number;
  geojson?: unknown;
  routePoints?: [number, number][] | null;
  theme: "dark" | "light";
  leftHudOpen: boolean;
  rightHudOpen: boolean;
  onMapClick: (lat: number, lon: number) => void;
  onDrawBbox: (bbox: [number, number, number, number]) => void;
}

const SATELLITE_RASTER_STYLE: maplibregl.StyleSpecification = {
  version: 8,
  sources: {
    "esri-world-imagery": {
      type: "raster",
      tiles: [
        "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
      ],
      tileSize: 256,
      maxzoom: 18,
      attribution: "Imagery © Esri, Maxar, Earthstar Geographics",
    },
  },
  layers: [
    {
      id: "esri-imagery-layer",
      type: "raster",
      source: "esri-world-imagery",
    },
  ],
};

const BASEMAP_OPTIONS: {
  id: BasemapStyleId;
  label: string;
  style: string | maplibregl.StyleSpecification;
}[] = [
  { id: "satellite", label: "Satellite", style: SATELLITE_RASTER_STYLE },
  { id: "fiord", label: "Fiord", style: "https://tiles.openfreemap.org/styles/fiord" },
  { id: "dark", label: "Obsidian", style: "https://tiles.openfreemap.org/styles/dark" },
  { id: "positron", label: "Light", style: "https://tiles.openfreemap.org/styles/positron" },
  { id: "liberty", label: "Atlas", style: "https://tiles.openfreemap.org/styles/liberty" },
];

const EMPTY_FC = {
  type: "FeatureCollection" as const,
  features: [] as Array<{
    type: "Feature";
    properties: Record<string, never>;
    geometry: { type: "Polygon"; coordinates: number[][][] };
  }>,
};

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

function makeRouteGeoJson(routePoints?: [number, number][] | null) {
  if (!routePoints || routePoints.length < 2) {
    return { type: "FeatureCollection" as const, features: [] };
  }
  const coords = routePoints.map(([lat, lon]) => [lon, lat]);
  return {
    type: "FeatureCollection" as const,
    features: [
      {
        type: "Feature" as const,
        properties: { role: "line" },
        geometry: { type: "LineString" as const, coordinates: coords },
      },
      {
        type: "Feature" as const,
        properties: { role: "start" },
        geometry: { type: "Point" as const, coordinates: coords[0] },
      },
      {
        type: "Feature" as const,
        properties: { role: "end" },
        geometry: { type: "Point" as const, coordinates: coords[coords.length - 1] },
      },
    ],
  };
}

function getOverlayColors(styleId: BasemapStyleId) {
  const isLightMap = styleId === "positron" || styleId === "liberty";
  return {
    accent: styleId === "satellite" ? "#38bdf8" : isLightMap ? "#0f766e" : "#2dd4bf",
    glow: styleId === "satellite" ? "#7dd3fc" : isLightMap ? "#14b8a6" : "#5eead4",
    gridLine: isLightMap ? "#0f172a" : "#e2e8f0",
    drawColor: isLightMap ? "#d97706" : "#fbbf24",
    fillOpacity: styleId === "satellite" ? 0.08 : isLightMap ? 0.14 : 0.11,
    gridFillOpacity: styleId === "satellite" ? 0.06 : isLightMap ? 0.08 : 0.09,
  };
}

export default function MapPicker({
  bbox,
  center,
  scale,
  maxTiles,
  geojson,
  routePoints,
  theme,
  leftHudOpen,
  rightHudOpen,
  onMapClick,
  onDrawBbox,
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
  const [drawMode, setDrawMode] = useState(false);
  const userPickedBasemapRef = useRef(false);
  const dragStartRef = useRef<[number, number] | null>(null);
  const suppressNextClickRef = useRef(false);

  const latestPropsRef = useRef({
    bbox,
    scale,
    maxTiles,
    geojson,
    routePoints,
    basemap,
    theme,
    drawMode,
    leftHudOpen,
    rightHudOpen,
    onMapClick,
    onDrawBbox,
  });
  latestPropsRef.current = {
    bbox,
    scale,
    maxTiles,
    geojson,
    routePoints,
    basemap,
    theme,
    drawMode,
    leftHudOpen,
    rightHudOpen,
    onMapClick,
    onDrawBbox,
  };

  // Sync default basemap when switching app theme unless user explicitly chose one
  useEffect(() => {
    if (!userPickedBasemapRef.current) {
      setBasemap(theme === "dark" ? "fiord" : "positron");
    }
  }, [theme]);

  // Toggle map pan interaction & cursor when Draw Box mode changes
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    if (drawMode) {
      map.dragPan.disable();
      map.doubleClickZoom.disable();
      map.getCanvas().style.cursor = "crosshair";
    } else {
      map.dragPan.enable();
      map.doubleClickZoom.enable();
      map.getCanvas().style.cursor = "";
      dragStartRef.current = null;
      const dSrc = map.getSource("wf-draw-box") as maplibregl.GeoJSONSource | undefined;
      if (dSrc) dSrc.setData(EMPTY_FC as never);
    }
  }, [drawMode]);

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

    if (!map.getSource("wf-draw-box")) {
      map.addSource("wf-draw-box", {
        type: "geojson",
        data: EMPTY_FC as never,
      });
      map.addLayer({
        id: "wf-draw-box-fill",
        type: "fill",
        source: "wf-draw-box",
        paint: {
          "fill-color": palette.drawColor,
          "fill-opacity": 0.16,
        },
      });
      map.addLayer({
        id: "wf-draw-box-line",
        type: "line",
        source: "wf-draw-box",
        paint: {
          "line-color": palette.drawColor,
          "line-width": 2.5,
          "line-dasharray": [4, 3],
        },
      });
    }

    if (!map.getSource("wf-route")) {
      map.addSource("wf-route", {
        type: "geojson",
        data: makeRouteGeoJson(latestPropsRef.current.routePoints) as never,
      });
      map.addLayer({
        id: "wf-route-glow",
        type: "line",
        source: "wf-route",
        filter: ["==", ["get", "role"], "line"],
        paint: {
          "line-color": "#38bdf8",
          "line-width": 9,
          "line-blur": 4,
          "line-opacity": 0.45,
        },
      });
      map.addLayer({
        id: "wf-route-line",
        type: "line",
        source: "wf-route",
        filter: ["==", ["get", "role"], "line"],
        paint: {
          "line-color": "#22d3ee",
          "line-width": 3.5,
        },
      });
      map.addLayer({
        id: "wf-route-pins",
        type: "circle",
        source: "wf-route",
        filter: ["!=", ["get", "role"], "line"],
        paint: {
          "circle-radius": 6,
          "circle-color": [
            "match",
            ["get", "role"],
            "start",
            "#10b981",
            "#f43f5e",
          ],
          "circle-stroke-width": 2,
          "circle-stroke-color": "#ffffff",
        },
      });
    }
  };

  useEffect(() => {
    if (!containerRef.current || mapRef.current) return;

    const initialStyle =
      BASEMAP_OPTIONS.find((b) => b.id === latestPropsRef.current.basemap)?.style ??
      BASEMAP_OPTIONS[1].style;

    const map = new maplibregl.Map({
      container: containerRef.current,
      style: initialStyle,
      center: [center[1], center[0]],
      zoom: 5,
      attributionControl: { compact: true },
    });

    const updateDrawSource = (start: [number, number], end: [number, number]) => {
      const dSrc = map.getSource("wf-draw-box") as maplibregl.GeoJSONSource | undefined;
      if (!dSrc) return;
      const [south, west, north, east] = normalizeBbox(start, end);
      dSrc.setData({
        type: "FeatureCollection",
        features: [
          {
            type: "Feature",
            properties: {},
            geometry: {
              type: "Polygon",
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
      } as never);
    };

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

    map.on("mousedown", (e) => {
      if (!latestPropsRef.current.drawMode) return;
      if (e.originalEvent.button !== 0) return;
      e.preventDefault();
      const start: [number, number] = [e.lngLat.lat, e.lngLat.lng];
      dragStartRef.current = start;
      updateDrawSource(start, start);
    });

    map.on("mousemove", (e) => {
      const el = coordsPillRef.current;
      const lat = e.lngLat.lat;
      const lon = e.lngLat.lng;
      if (el) {
        const latDir = lat >= 0 ? "N" : "S";
        const lonDir = lon >= 0 ? "E" : "W";
        const sectorKm = 4 * scaleDivisor(latestPropsRef.current.scale);
        const hint = latestPropsRef.current.drawMode
          ? "Drag to draw custom bounding box"
          : `Click map to pick ${sectorKm}×${sectorKm} km`;
        el.textContent = `${Math.abs(lat).toFixed(4)}°${latDir}  ·  ${Math.abs(lon).toFixed(4)}°${lonDir}  ·  ${hint}`;
      }
      if (latestPropsRef.current.drawMode && dragStartRef.current) {
        updateDrawSource(dragStartRef.current, [lat, lon]);
      }
    });

    const finishDrag = (endPoint: [number, number] | null) => {
      const start = dragStartRef.current;
      if (!start) return;
      dragStartRef.current = null;
      const dSrc = map.getSource("wf-draw-box") as maplibregl.GeoJSONSource | undefined;
      if (dSrc) dSrc.setData(EMPTY_FC as never);

      if (endPoint) {
        const [south, west, north, east] = normalizeBbox(start, endPoint);
        if (Math.abs(north - south) > 0.0005 && Math.abs(east - west) > 0.0005) {
          suppressNextClickRef.current = true;
          setDrawMode(false);
          latestPropsRef.current.onDrawBbox([
            Number(south.toFixed(5)),
            Number(west.toFixed(5)),
            Number(north.toFixed(5)),
            Number(east.toFixed(5)),
          ]);
        }
      }
    };

    map.on("mouseup", (e) => {
      if (!latestPropsRef.current.drawMode || !dragStartRef.current) return;
      finishDrag([e.lngLat.lat, e.lngLat.lng]);
    });

    const onWindowMouseUp = () => {
      if (dragStartRef.current) {
        finishDrag(null);
      }
    };
    window.addEventListener("mouseup", onWindowMouseUp);

    map.on("click", (e) => {
      if (suppressNextClickRef.current) {
        suppressNextClickRef.current = false;
        return;
      }
      if (latestPropsRef.current.drawMode) return;
      latestPropsRef.current.onMapClick(
        Number(e.lngLat.lat.toFixed(5)),
        Number(e.lngLat.lng.toFixed(5))
      );
    });

    mapRef.current = map;

    return () => {
      window.removeEventListener("mouseup", onWindowMouseUp);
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
    const styleDef = BASEMAP_OPTIONS.find((b) => b.id === basemap)?.style;
    if (!styleDef) return;
    fallbackAppliedRef.current = false;
    loadedRef.current = false;
    map.setStyle(styleDef, { diff: false });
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
    const rSrc = map.getSource("wf-route") as maplibregl.GeoJSONSource | undefined;
    if (rSrc) {
      rSrc.setData(makeRouteGeoJson(routePoints) as never);
    }

    const [south, west, north, east] = bbox;
    map.fitBounds(
      [
        [west, south],
        [east, north],
      ],
      { padding: computePadding(), duration: 600 }
    );
  }, [bbox, scale, maxTiles, geojson, routePoints]);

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

  const sectorKm = 4 * scaleDivisor(scale);

  return (
    <div className={`viewport ${drawMode ? "draw-mode-active" : ""}`}>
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
          aria-pressed={drawMode}
          className={`ctrl-btn ${drawMode ? "active" : ""}`}
          title="Drag on the map to draw a custom bounding box"
          onClick={() => setDrawMode((d) => !d)}
        >
          <BoundingBox size={14} weight={drawMode ? "fill" : "regular"} />
          Draw Box
        </button>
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
        {`${Math.abs(center[0]).toFixed(4)}°${center[0] >= 0 ? "N" : "S"}  ·  ${Math.abs(center[1]).toFixed(4)}°${center[1] >= 0 ? "E" : "W"}  ·  ${
          drawMode
            ? "Drag to draw custom bounding box"
            : `Click map to pick ${sectorKm}×${sectorKm} km`
        }`}
      </div>
    </div>
  );
}
