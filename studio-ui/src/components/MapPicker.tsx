import { useEffect, useRef } from "react";
import maplibregl from "maplibre-gl";

interface MapPickerProps {
  lat: number;
  lon: number;
  onSelect: (lat: number, lon: number) => void;
}

function makeSectorGeoJson(lat: number, lon: number) {
  const dLat = 4000 / 111320;
  const dLon = dLat / Math.max(Math.cos((lat * Math.PI) / 180), 0.1);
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
              [lon, lat],
              [lon + dLon, lat],
              [lon + dLon, lat + dLat],
              [lon, lat + dLat],
              [lon, lat],
            ],
          ],
        },
      },
    ],
  };
}

export default function MapPicker({ lat, lon, onSelect }: MapPickerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const markerRef = useRef<maplibregl.Marker | null>(null);

  useEffect(() => {
    if (!containerRef.current || mapRef.current) return;

    const map = new maplibregl.Map({
      container: containerRef.current,
      style: "https://tiles.openfreemap.org/styles/liberty",
      center: [lon, lat],
      zoom: 11,
    });

    const marker = new maplibregl.Marker({ color: "#38bdf8" })
      .setLngLat([lon, lat])
      .addTo(map);

    map.on("load", () => {
      map.addSource("wf-sector", {
        type: "geojson",
        data: makeSectorGeoJson(lat, lon),
      });
      map.addLayer({
        id: "wf-sector-fill",
        type: "fill",
        source: "wf-sector",
        paint: {
          "fill-color": "#38bdf8",
          "fill-opacity": 0.15,
        },
      });
      map.addLayer({
        id: "wf-sector-line",
        type: "line",
        source: "wf-sector",
        paint: {
          "line-color": "#38bdf8",
          "line-width": 2,
        },
      });
    });

    map.on("click", (e) => {
      onSelect(Number(e.lngLat.lat.toFixed(5)), Number(e.lngLat.lng.toFixed(5)));
    });

    mapRef.current = map;
    markerRef.current = marker;

    return () => {
      map.remove();
      mapRef.current = null;
      markerRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (markerRef.current && mapRef.current) {
      markerRef.current.setLngLat([lon, lat]);
      mapRef.current.easeTo({ center: [lon, lat], duration: 350 });
      const src = mapRef.current.getSource("wf-sector") as maplibregl.GeoJSONSource | undefined;
      if (src) {
        src.setData(makeSectorGeoJson(lat, lon));
      }
    }
  }, [lat, lon]);

  return <div ref={containerRef} className="viewport" />;
}
