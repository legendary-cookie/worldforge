import { useEffect, useRef } from "react";
import maplibregl from "maplibre-gl";

interface MapPickerProps {
  lat: number;
  lon: number;
  onSelect: (lat: number, lon: number) => void;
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
    }
  }, [lat, lon]);

  return <div ref={containerRef} className="viewport" />;
}
