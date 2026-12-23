import { useEffect, useState } from "react";
import { Box, FolderOpen, Globe, Hammer, Layers, Play, Search } from "lucide-react";
import {
  AttributionEntry,
  DataPreset,
  PluginEvent,
  PluginManifest,
  ScaleMode,
  buildProject,
  exportProject,
  listPlugins,
  openExportFolder,
  probePlugin,
} from "./api";
import MapPicker from "./components/MapPicker";
import Viewport3D from "./components/Viewport3D";

const QUICK_LOCATIONS = [
  { name: "Berlin", lat: 52.52, lon: 13.405 },
  { name: "Zurich Alps", lat: 47.3769, lon: 8.5417 },
  { name: "Tokyo", lat: 35.6762, lon: 139.6503 },
  { name: "San Francisco", lat: 37.7749, lon: -122.4194 },
];

export default function App() {
  const [viewMode, setViewMode] = useState<"2d" | "3d">("2d");
  const [projectName, setProjectName] = useState("berlin_demo");
  const [lat, setLat] = useState(52.52);
  const [lon, setLon] = useState(13.405);
  const [scale, setScale] = useState<ScaleMode>("OneToOne");
  const [preset, setPreset] = useState<DataPreset>("Balanced");
  const [includeNc, setIncludeNc] = useState(false);
  const [offlineDemo, setOfflineDemo] = useState(true);

  const [plugins, setPlugins] = useState<PluginManifest[]>([]);
  const [selectedPlugin, setSelectedPlugin] = useState("gltf");
  const [dlcMode, setDlcMode] = useState("base");
  const [perfTier, setPerfTier] = useState("balanced");

  const [busy, setBusy] = useState(false);
  const [glbUrl, setGlbUrl] = useState<string | null>(null);
  const [tileId, setTileId] = useState("t+0000+0000");
  const [attribution, setAttribution] = useState<AttributionEntry[]>([]);
  const [hasNc, setHasNc] = useState(false);
  const [probeInfo, setProbeInfo] = useState<PluginEvent | null>(null);
  const [logs, setLogs] = useState<string[]>(["WorldForge Studio ready."]);

  const appendLog = (msg: string) =>
    setLogs((prev) => [...prev.slice(-40), `[${new Date().toLocaleTimeString()}] ${msg}`]);

  useEffect(() => {
    listPlugins()
      .then((list) => {
        setPlugins(list);
        if (list.some((p) => p.id === "scs")) {
          setSelectedPlugin("scs");
        }
      })
      .catch((err) => appendLog(`Plugin discovery failed: ${String(err)}`));

    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(`${proto}//${window.location.host}/api/jobs/default/ws`);
    ws.onmessage = (ev) => appendLog(String(ev.data));
    return () => ws.close();
  }, []);

  const handleBuild = async () => {
    setBusy(true);
    try {
      const res = await buildProject(projectName, {
        origin_lat: lat,
        origin_lon: lon,
        scale,
        preset,
        include_non_commercial: includeNc,
        offline_demo: offlineDemo,
      });
      const firstTile = res.tiles[0] ?? "t+0000+0000";
      setTileId(firstTile);
      setAttribution(res.attribution);
      setHasNc(res.has_non_commercial);
      setGlbUrl(`/api/projects/${encodeURIComponent(projectName)}/tiles/${firstTile}/preview.glb?t=${Date.now()}`);
      setViewMode("3d");
      appendLog(
        `Built ${res.tiles.length} tile(s) for ${res.project_id} (${res.road_count} roads, ${res.building_count} buildings, ${res.used_live_osm ? "live OSM" : "offline demo"})`
      );
    } catch (err) {
      appendLog(`Build error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleProbe = async () => {
    setBusy(true);
    try {
      const ev = await probePlugin(selectedPlugin);
      setProbeInfo(ev);
      appendLog(`Probe (${selectedPlugin}): ${ev.message}`);
    } catch (err) {
      appendLog(`Probe error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async () => {
    setBusy(true);
    try {
      const ev = await exportProject(projectName, {
        plugin_id: selectedPlugin,
        tile_id: tileId,
        dlc_mode: dlcMode,
        perf_tier: perfTier,
      });
      appendLog(`Export (${selectedPlugin}): ${ev.message}`);
    } catch (err) {
      appendLog(`Export error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="studio-shell">
      <header className="topbar">
        <div className="brand">
          <Globe size={18} color="#38bdf8" />
          <span>WorldForge Studio</span>
        </div>
        <div className="mode-tabs">
          <button
            className={`tab-btn ${viewMode === "2d" ? "active" : ""}`}
            onClick={() => setViewMode("2d")}
          >
            <Layers size={14} /> 2D Region Picker
          </button>
          <button
            className={`tab-btn ${viewMode === "3d" ? "active" : ""}`}
            onClick={() => setViewMode("3d")}
          >
            <Box size={14} /> 3D Tile Preview
          </button>
        </div>
      </header>

      <aside className="sidebar">
        <div className="card">
          <p className="section-title">Region &amp; Scale</p>
          <div className="preset-pills">
            {QUICK_LOCATIONS.map((loc) => (
              <button
                key={loc.name}
                className="pill"
                onClick={() => {
                  setLat(loc.lat);
                  setLon(loc.lon);
                }}
              >
                {loc.name}
              </button>
            ))}
          </div>
          <label className="field">
            Project ID
            <input
              type="text"
              value={projectName}
              onChange={(e) => setProjectName(e.target.value)}
            />
          </label>
          <label className="field">
            Origin Latitude
            <input
              type="number"
              step="0.0001"
              value={lat}
              onChange={(e) => setLat(Number(e.target.value))}
            />
          </label>
          <label className="field">
            Origin Longitude
            <input
              type="number"
              step="0.0001"
              value={lon}
              onChange={(e) => setLon(Number(e.target.value))}
            />
          </label>
          <label className="field">
            Map Scale
            <select value={scale} onChange={(e) => setScale(e.target.value as ScaleMode)}>
              <option value="OneToOne">1:1 (City / Metro)</option>
              <option value="OneToFive">1:5 (Region)</option>
              <option value="OneToTen">1:10 (Country)</option>
              <option value="OneToNineteen">1:19 (Continent / ETS2)</option>
            </select>
          </label>
        </div>

        <div className="card">
          <p className="section-title">Free Data Layers</p>
          <label className="field">
            Data Preset
            <select value={preset} onChange={(e) => setPreset(e.target.value as DataPreset)}>
              <option value="Fast">Fast (OSM + 30m DEM + WorldCover)</option>
              <option value="Balanced">Balanced (+ Overture + Canopy + Climate/Soil)</option>
              <option value="Ultra">Ultra (+ National LiDAR + 3D/Signs)</option>
            </select>
          </label>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={includeNc}
              onChange={(e) => setIncludeNc(e.target.checked)}
            />
            Include Non-Commercial (FABDEM / EOX)
          </label>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={offlineDemo}
              onChange={(e) => setOfflineDemo(e.target.checked)}
            />
            Offline Demo Tile (no network)
          </label>
          <button className="btn" onClick={handleBuild} disabled={busy}>
            <Hammer size={14} /> Build World IR
          </button>
        </div>
      </aside>

      <main className="viewport">
        {viewMode === "2d" ? (
          <MapPicker
            lat={lat}
            lon={lon}
            onSelect={(newLat, newLon) => {
              setLat(newLat);
              setLon(newLon);
            }}
          />
        ) : (
          <Viewport3D glbUrl={glbUrl} />
        )}
      </main>

      <aside className="sidebar sidebar-right">
        <div className="card">
          <p className="section-title">Game Exporter</p>
          <label className="field">
            Target Plugin
            <select
              value={selectedPlugin}
              onChange={(e) => setSelectedPlugin(e.target.value)}
            >
              {plugins.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </label>
          {selectedPlugin === "scs" && (
            <>
              <label className="field">
                Asset Compatibility
                <select value={dlcMode} onChange={(e) => setDlcMode(e.target.value)}>
                  <option value="base">Base-Game Only (Zero DLCs)</option>
                  <option value="owned">Use Owned DLC Regional Assets</option>
                </select>
              </label>
              <label className="field">
                Performance Tier
                <select value={perfTier} onChange={(e) => setPerfTier(e.target.value)}>
                  <option value="ultra-light">Ultra-Light (Max FPS)</option>
                  <option value="balanced">Balanced (Auto-LOD + Cut Planes)</option>
                  <option value="high">High Detail</option>
                </select>
              </label>
            </>
          )}
          <div style={{ display: "flex", gap: 8 }}>
            <button className="btn secondary" onClick={handleProbe} disabled={busy}>
              <Search size={14} /> Probe
            </button>
            <button className="btn" onClick={handleExport} disabled={busy}>
              <Play size={14} /> Export Mod
            </button>
          </div>
          <button
            className="btn secondary"
            style={{ marginTop: 8 }}
            onClick={() =>
              openExportFolder(projectName)
                .then((ev) => appendLog(ev.message))
                .catch((err) => appendLog(`Open folder error: ${String(err)}`))
            }
            disabled={busy}
          >
            <FolderOpen size={14} /> Open Output Folder
          </button>
          {probeInfo && (
            <p style={{ fontSize: 12, color: "#94a3b8", marginTop: 8, marginBottom: 0 }}>
              {probeInfo.message}
            </p>
          )}
        </div>

        <div className="card">
          <p className="section-title">Attribution &amp; License Guard</p>
          {hasNc && (
            <div className="warn-box" style={{ marginBottom: 8 }}>
              Non-commercial datasets enabled (FABDEM / EOX). Do not distribute commercially.
            </div>
          )}
          <ul style={{ margin: 0, paddingLeft: 16, fontSize: 12, color: "#cbd5e1" }}>
            {attribution.length === 0 ? (
              <li>Build a region to inspect dataset licenses.</li>
            ) : (
              attribution.map((a) => (
                <li key={a.dataset}>
                  {a.dataset} ({a.license})
                </li>
              ))
            )}
          </ul>
        </div>

        <div className="card" style={{ flex: 1 }}>
          <p className="section-title">Build Log</p>
          <div className="log-box">
            {logs.map((line, idx) => (
              <div key={idx}>{line}</div>
            ))}
          </div>
        </div>
      </aside>
    </div>
  );
}
