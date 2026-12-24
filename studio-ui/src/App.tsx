import { useEffect, useMemo, useState } from "react";
import {
  Compass,
  Cube,
  FolderOpen,
  GlobeHemisphereWest,
  Hammer,
  MagnifyingGlass,
  MapTrifold,
  Play,
} from "@phosphor-icons/react";
import {
  AttributionEntry,
  DataPreset,
  PluginEvent,
  PluginManifest,
  ScaleMode,
  buildProject,
  downloadGeofabrikPbf,
  exportProject,
  getJobWsUrl,
  getSessionToken,
  getSupportedGeofabrikCountries,
  installEts2Mod,
  launchEts2Editor,
  listPlugins,
  openExportFolder,
  pickPbfFile,
  probePlugin,
  searchAtlas,
} from "./api";
import {
  ATLAS_PLACES,
  AtlasPlace,
  AtlasScope,
  computeSectorGrid,
  mergePlaceBboxes,
} from "./data/atlas";
import MapPicker from "./components/MapPicker";
import Viewport3D from "./components/Viewport3D";
import { formatCustomPlaceName, formatScale, slugify } from "./utils";

const SCOPE_TABS: { id: AtlasScope; label: string }[] = [
  { id: "continent", label: "Continents" },
  { id: "country", label: "Countries" },
  { id: "region", label: "Regions" },
  { id: "city", label: "Cities" },
];

export default function App() {
  const [viewMode, setViewMode] = useState<"2d" | "3d">("2d");
  const [scopeTab, setScopeTab] = useState<AtlasScope>("city");
  const [searchQuery, setSearchQuery] = useState("");
  const [remoteResults, setRemoteResults] = useState<AtlasPlace[]>([]);
  const [selectedPlaces, setSelectedPlaces] = useState<AtlasPlace[]>([
    ATLAS_PLACES.find((p) => p.id === "zurich") ?? ATLAS_PLACES[0],
  ]);

  const mergedSelection = useMemo(
    () => mergePlaceBboxes(selectedPlaces),
    [selectedPlaces]
  );
  const selectedPlace = useMemo<AtlasPlace>(
    () => ({
      id: selectedPlaces.map((p) => p.id).join("_") || "zurich",
      name: mergedSelection.name,
      scope: selectedPlaces.length > 1 ? "region" : (selectedPlaces[0]?.scope ?? "city"),
      countryCode:
        mergedSelection.countryCodes.length === 1
          ? mergedSelection.countryCodes[0]
          : undefined,
      areaKm2: selectedPlaces.reduce((acc, p) => acc + p.areaKm2, 0),
      recommendedScale:
        selectedPlaces.length > 1 ? "OneToTen" : (selectedPlaces[0]?.recommendedScale ?? "OneToOne"),
      bbox: mergedSelection.bbox,
      center: mergedSelection.center,
      geojson: selectedPlaces.length === 1 ? selectedPlaces[0]?.geojson : undefined,
    }),
    [selectedPlaces, mergedSelection]
  );

  const [scale, setScale] = useState<ScaleMode>(selectedPlace.recommendedScale);
  const [preset, setPreset] = useState<DataPreset>("Balanced");
  const [offlineDemo, setOfflineDemo] = useState(false);
  const [pbfPath, setPbfPath] = useState("");
  const [maxTiles, setMaxTiles] = useState(4);

  const [supportedGeofabrik, setSupportedGeofabrik] = useState<string[]>([]);
  const [plugins, setPlugins] = useState<PluginManifest[]>([]);
  const [selectedPlugin, setSelectedPlugin] = useState("gltf");
  const [dlcMode, setDlcMode] = useState("base");
  const [perfTier, setPerfTier] = useState("balanced");
  const [gameTarget, setGameTarget] = useState<"ets2" | "ats">("ets2");

  const [busy, setBusy] = useState(false);
  const [builtProjectId, setBuiltProjectId] = useState<string | null>(null);
  const [builtTiles, setBuiltTiles] = useState<string[]>([]);
  const [activeTile, setActiveTile] = useState("t+0000+0000");
  const [glbVersion, setGlbVersion] = useState(0);
  const [lastBuildKey, setLastBuildKey] = useState<string | null>(null);
  const [exportedScsKeys, setExportedScsKeys] = useState<string[]>([]);
  const [partialCoverageWarning, setPartialCoverageWarning] = useState<string | null>(null);
  const [attribution, setAttribution] = useState<AttributionEntry[]>([]);
  const [hasNc, setHasNc] = useState(false);
  const [probeInfo, setProbeInfo] = useState<PluginEvent | null>(null);
  const [statusLine, setStatusLine] = useState("WorldForge Studio ready.");

  const projectId = useMemo(
    () => slugify(selectedPlace.name, selectedPlace.bbox),
    [selectedPlace.name, selectedPlace.bbox]
  );
  const gridStats = useMemo(
    () => computeSectorGrid(selectedPlace.bbox, scale),
    [selectedPlace.bbox, scale]
  );
  const desiredBuildKey = useMemo(
    () =>
      JSON.stringify([
        projectId,
        selectedPlace.bbox,
        scale,
        preset,
        maxTiles,
        offlineDemo,
        pbfPath.trim(),
      ]),
    [projectId, selectedPlace.bbox, scale, preset, maxTiles, offlineDemo, pbfPath]
  );
  const hasFreshBuild = lastBuildKey !== null && lastBuildKey === desiredBuildKey;
  const currentScsExportKey = `${desiredBuildKey}|${gameTarget}|${dlcMode}|${perfTier}`;
  const hasExportedCurrentGame =
    hasFreshBuild && exportedScsKeys.includes(currentScsExportKey);
  const plannedSectors = Math.min(gridStats.totalSectors, maxTiles);
  const coveragePct =
    gridStats.totalSectors > 0
      ? Math.min(100, (plannedSectors / gridStats.totalSectors) * 100)
      : 100;
  const activeSourceLabel = offlineDemo
    ? "Offline Synthetic Demo"
    : pbfPath.trim()
      ? `Local PBF (${pbfPath.trim().split(/[/\\]/).pop() ?? pbfPath.trim()})`
      : "Live Overpass + Terrarium DEM";
  const canDownloadGeofabrik =
    selectedPlaces.length === 1 &&
    Boolean(selectedPlace.countryCode) &&
    supportedGeofabrik.includes(selectedPlace.countryCode!.toUpperCase());

  useEffect(() => {
    listPlugins()
      .then((list) => {
        setPlugins(list);
        if (list.some((p) => p.id === "scs")) {
          setSelectedPlugin("scs");
        }
      })
      .catch((err) => setStatusLine(`Plugin discovery failed: ${String(err)}`));

    getSupportedGeofabrikCountries().then((codes) =>
      setSupportedGeofabrik(codes.map((c) => c.toUpperCase()))
    );

    let ws: WebSocket | null = null;
    let disposed = false;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let attempt = 0;

    const connect = () => {
      if (disposed) return;
      ws = new WebSocket(getJobWsUrl("default"));
      ws.onopen = () => {
        attempt = 0;
      };
      ws.onmessage = (ev) => {
        if (ev.data !== "connected") {
          setStatusLine(String(ev.data));
        }
      };
      ws.onclose = () => {
        if (disposed) return;
        const delay = Math.min(15000, 1000 * 2 ** Math.min(attempt, 4));
        attempt += 1;
        retryTimer = setTimeout(connect, delay);
      };
    };
    connect();

    return () => {
      disposed = true;
      if (retryTimer) clearTimeout(retryTimer);
      if (ws) ws.close();
    };
  }, []);

  useEffect(() => {
    const q = searchQuery.trim();
    if (q.length < 2) {
      setRemoteResults([]);
      return;
    }
    const controller = new AbortController();
    const timer = setTimeout(() => {
      searchAtlas(q, controller.signal)
        .then((items) => {
          setRemoteResults(
            items.map((item, idx) => ({
              id: `nom_${idx}_${slugify(item.name, item.bbox)}`,
              name: item.name,
              parent: item.display_name,
              scope: item.scope,
              countryCode: item.country_code,
              areaKm2: 0,
              recommendedScale:
                item.scope === "continent"
                  ? "OneToNineteen"
                  : item.scope === "country"
                    ? "OneToTen"
                    : item.scope === "region"
                      ? "OneToFive"
                      : "OneToOne",
              bbox: item.bbox,
              center: item.center,
              geojson: item.geojson,
            }))
          );
        })
        .catch(() => {
          // Aborted or offline search request
        });
    }, 350);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [searchQuery]);

  const visiblePlaces = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (q.length >= 2) {
      const localMatches = ATLAS_PLACES.filter((p) =>
        p.name.toLowerCase().includes(q)
      );
      const seen = new Set(localMatches.map((p) => p.name.toLowerCase()));
      const merged = [...localMatches];
      for (const r of remoteResults) {
        if (!seen.has(r.name.toLowerCase())) {
          merged.push(r);
        }
      }
      return merged;
    }
    return ATLAS_PLACES.filter((p) => p.scope === scopeTab);
  }, [scopeTab, searchQuery, remoteResults]);

  const selectPlace = (place: AtlasPlace) => {
    setSelectedPlaces([place]);
    setScale(place.recommendedScale);
    setPbfPath("");
    setExportedScsKeys([]);
    setPartialCoverageWarning(null);
    setStatusLine(`Selected ${place.name} (${place.scope}) · ${formatScale(place.recommendedScale)}`);
  };

  const togglePlace = (place: AtlasPlace) => {
    setPbfPath("");
    setExportedScsKeys([]);
    setPartialCoverageWarning(null);
    setSelectedPlaces((prev) => {
      const exists = prev.some((p) => p.id === place.id);
      const next = exists
        ? prev.filter((p) => p.id !== place.id)
        : [...prev, place];
      return next.length > 0 ? next : [place];
    });
  };

  const handleMapClick = (lat: number, lon: number) => {
    const dLat = 0.036;
    const dLon = dLat / Math.max(Math.cos((lat * Math.PI) / 180), 0.1);
    const label = formatCustomPlaceName(lat, lon);
    const custom: AtlasPlace = {
      id: `custom_${lat.toFixed(4)}_${lon.toFixed(4)}`,
      name: label,
      scope: "city",
      areaKm2: 16,
      recommendedScale: "OneToOne",
      bbox: [lat - dLat / 2, lon - dLon / 2, lat + dLat / 2, lon + dLon / 2],
      center: [lat, lon],
    };
    selectPlace(custom);
  };

  const handleBuild = async () => {
    setBusy(true);
    try {
      const buildKeySnapshot = desiredBuildKey;
      const res = await buildProject(projectId, {
        origin_lat: selectedPlace.center[0],
        origin_lon: selectedPlace.center[1],
        scale,
        preset,
        include_non_commercial: false,
        offline_demo: offlineDemo,
        selection_name: selectedPlace.name,
        selection_scope: selectedPlace.scope,
        bbox: selectedPlace.bbox,
        max_tiles: maxTiles,
        pbf_path: pbfPath.trim() || undefined,
      });
      setBuiltProjectId(res.project_id);
      setBuiltTiles(res.tiles);
      setActiveTile(res.tiles[0] ?? "t+0000+0000");
      setGlbVersion(Date.now());
      setLastBuildKey(buildKeySnapshot);
      setExportedScsKeys([]);
      setPartialCoverageWarning(res.partial_coverage_warning ?? null);
      setAttribution(res.attribution);
      setHasNc(res.has_non_commercial);
      setViewMode("3d");
      const demTag = res.dem_resolution ? `${res.dem_resolution}×${res.dem_resolution} DEM` : "DEM";
      const sourceLabel = !res.used_live_osm
        ? "Offline Synthetic Demo"
        : res.used_live_dem
          ? "Live OSM + Terrarium DEM"
          : "Live OSM + Flat DEM Fallback";
      setStatusLine(
        `Built ${res.tiles.length}/${res.total_estimated_tiles} sector(s) for ${res.selection_name} (${res.road_count} roads, ${res.building_count} buildings, ${demTag}) · ${sourceLabel}`
      );
    } catch (err) {
      setStatusLine(`Build error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleProbe = async () => {
    setBusy(true);
    try {
      const ev = await probePlugin(selectedPlugin, gameTarget);
      setProbeInfo(ev);
      setStatusLine(`Probe (${selectedPlugin}${selectedPlugin === "scs" ? `/${gameTarget.toUpperCase()}` : ""}): ${ev.message}`);
    } catch (err) {
      setStatusLine(`Probe error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async () => {
    setBusy(true);
    try {
      const ev = await exportProject(projectId, {
        plugin_id: selectedPlugin,
        tile_id: activeTile,
        dlc_mode: dlcMode,
        perf_tier: perfTier,
        game_target: gameTarget,
      });
      if (selectedPlugin === "scs") {
        setExportedScsKeys((prev) =>
          prev.includes(currentScsExportKey) ? prev : [...prev, currentScsExportKey]
        );
      }
      setStatusLine(`Export (${selectedPlugin}): ${ev.message}`);
    } catch (err) {
      setStatusLine(`Export error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  // Always preview the last successfully built project so switching cities never breaks 3D Preview
  const sessionToken = getSessionToken();
  const glbUrl =
    glbVersion > 0 && builtProjectId
      ? `/api/projects/${encodeURIComponent(builtProjectId)}/tiles/${activeTile}/preview.glb?t=${glbVersion}${
          sessionToken ? `&token=${encodeURIComponent(sessionToken)}` : ""
        }`
      : null;

  return (
    <div className="studio-root">
      <header className="topbar">
        <div className="brand">
          <GlobeHemisphereWest size={20} color="#e89b3c" />
          <span>WorldForge Studio</span>
        </div>

        <div className="breadcrumb">
          <Compass size={15} />
          <span>{selectedPlace.scope}</span>
          <span>/</span>
          <strong>{selectedPlace.name}</strong>
          <span className="scale-badge">{formatScale(scale)}</span>
        </div>

        <div className="mode-tabs">
          <button
            className={`tab-btn ${viewMode === "2d" ? "active" : ""}`}
            onClick={() => setViewMode("2d")}
          >
            <MapTrifold size={15} /> 2D Atlas
          </button>
          <button
            className={`tab-btn ${viewMode === "3d" ? "active" : ""}`}
            onClick={() => setViewMode("3d")}
          >
            <Cube size={15} /> 3D Preview
          </button>
        </div>
      </header>

      <main className="canvas-layer">
        {viewMode === "2d" ? (
          <MapPicker
            bbox={selectedPlace.bbox}
            center={selectedPlace.center}
            scale={scale}
            maxTiles={maxTiles}
            geojson={selectedPlace.geojson}
            onMapClick={handleMapClick}
          />
        ) : (
          <Viewport3D
            glbUrl={glbUrl}
            tiles={builtTiles}
            activeTile={activeTile}
            onSelectTile={(t) => {
              setActiveTile(t);
              setGlbVersion(Date.now());
            }}
          />
        )}
      </main>

      <aside className="hud-panel hud-left">
        <div className="hud-scroll">
          <div className="search-wrap">
            <MagnifyingGlass size={15} />
            <input
              type="text"
              className="search-input"
              placeholder="Search continent, country, region, city..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
          </div>

          {searchQuery.trim().length < 2 && (
            <div className="scope-pills">
              {SCOPE_TABS.map((tab) => (
                <button
                  key={tab.id}
                  className={`scope-pill ${scopeTab === tab.id ? "active" : ""}`}
                  onClick={() => setScopeTab(tab.id)}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          )}

          {selectedPlaces.length > 1 && (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 4, marginBottom: 8 }}>
              {selectedPlaces.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className="scope-pill active"
                  onClick={() => togglePlace(p)}
                  title="Remove from selection"
                >
                  {p.name} ×
                </button>
              ))}
            </div>
          )}

          <div className="place-list">
            {visiblePlaces.map((place) => {
              const isSelected = selectedPlaces.some((p) => p.id === place.id);
              return (
                <div
                  key={place.id}
                  className={`place-item ${isSelected ? "active" : ""}`}
                  style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}
                >
                  <button
                    type="button"
                    style={{ all: "unset", flex: 1, cursor: "pointer" }}
                    onClick={() => selectPlace(place)}
                  >
                    <div className="place-name">{place.name}</div>
                    <div className="place-sub">
                      {place.areaKm2 > 0
                        ? `${place.areaKm2.toLocaleString()} km²`
                        : place.scope}
                      {place.parent ? ` · ${place.parent}` : ""}
                    </div>
                  </button>
                  <button
                    type="button"
                    className="scope-pill"
                    style={{ padding: "2px 6px", fontSize: 11 }}
                    onClick={() => togglePlace(place)}
                    title="Add/remove in multi-country selection"
                  >
                    {isSelected ? "✓" : "+"}
                  </button>
                  <span className="scale-badge">{formatScale(place.recommendedScale)}</span>
                </div>
              );
            })}
          </div>
        </div>
      </aside>

      <aside className="hud-panel hud-right">
        <div className="hud-scroll">
          <div className="summary-box">
            <div className="summary-row">
              <span>Selection</span>
              <strong>{selectedPlace.name}</strong>
            </div>
            <div className="summary-row">
              <span>Scaled Footprint</span>
              <span className="mono">
                {gridStats.widthKm.toFixed(0)} × {gridStats.heightKm.toFixed(0)} km
              </span>
            </div>
            <div className="summary-row">
              <span>Estimated Sectors</span>
              <span className="mono">{gridStats.totalSectors.toLocaleString()}</span>
            </div>
            <div className="summary-row">
              <span>Build Coverage</span>
              <span className="mono">
                {plannedSectors} / {gridStats.totalSectors.toLocaleString()} (
                {coveragePct >= 1 ? `${coveragePct.toFixed(1)}%` : `${coveragePct.toFixed(3)}%`})
              </span>
            </div>
            <div className="summary-row">
              <span>Active Source</span>
              <span className="mono" style={{ fontSize: 11 }}>{activeSourceLabel}</span>
            </div>
          </div>

          {gridStats.totalSectors > maxTiles && (
            <div className="warn-box">
              Regional sample: building {plannedSectors} of {gridStats.totalSectors.toLocaleString()} sectors ({coveragePct >= 1 ? `${coveragePct.toFixed(1)}%` : `${coveragePct.toFixed(3)}%`}). Increase Max Sectors or choose a smaller region for full coverage.
            </div>
          )}

          <label className="field">
            Map Scale
            <select value={scale} onChange={(e) => setScale(e.target.value as ScaleMode)}>
              <option value="OneToOne">1:1 (City / Metro)</option>
              <option value="OneToFive">1:5 (Region)</option>
              <option value="OneToTen">1:10 (Country)</option>
              <option value="OneToNineteen">1:19 (Continent / ETS2)</option>
            </select>
          </label>

          <label className="field">
            Terrain & Vector Detail Preset
            <select value={preset} onChange={(e) => setPreset(e.target.value as DataPreset)}>
              <option value="Fast">Fast (64×64 DEM · Major Roads)</option>
              <option value="Balanced">Balanced (96×96 DEM · Full OSM Vectors)</option>
              <option value="Ultra">Ultra (128×128 DEM · High-Res Terrain + Full Vectors)</option>
            </select>
          </label>

          <label className="field">
            Max Sectors to Build
            <select value={maxTiles} onChange={(e) => setMaxTiles(Number(e.target.value))}>
              <option value={1}>1 Sector (4 × 4 km)</option>
              <option value={4}>4 Sectors (2 × 2)</option>
              <option value={9}>9 Sectors (3 × 3)</option>
              <option value={16}>16 Sectors (4 × 4)</option>
              <option value={36}>36 Sectors (6 × 6)</option>
              <option value={64}>64 Sectors (8 × 8)</option>
            </select>
          </label>

          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={offlineDemo}
              onChange={(e) => setOfflineDemo(e.target.checked)}
            />
            Offline Demo Mode (instant synthetic)
          </label>

          <label className="field">
            Local .osm.pbf (Optional)
            <div style={{ display: "flex", gap: 4 }}>
              <input
                type="text"
                style={{ flex: 1, minWidth: 0 }}
                placeholder="C:\maps\region-latest.osm.pbf"
                value={pbfPath}
                onChange={(e) => setPbfPath(e.target.value)}
              />
              <button
                type="button"
                className="btn secondary"
                style={{ padding: "4px 8px", width: "auto" }}
                disabled={busy}
                onClick={() =>
                  pickPbfFile().then((r) => {
                    if (r.path) setPbfPath(r.path);
                  })
                }
              >
                Browse
              </button>
              {canDownloadGeofabrik && (
                <button
                  type="button"
                  className="btn secondary"
                  style={{ padding: "4px 8px", width: "auto" }}
                  disabled={busy}
                  onClick={() => {
                    setBusy(true);
                    downloadGeofabrikPbf(selectedPlace.countryCode!)
                      .then((r) => {
                        setPbfPath(r.path);
                        setStatusLine(
                          `Geofabrik ${selectedPlace.countryCode} ready (${(r.bytes / 1048576).toFixed(1)} MB)`
                        );
                      })
                      .catch((err) => setStatusLine(`PBF download error: ${String(err)}`))
                      .finally(() => setBusy(false));
                  }}
                >
                  Get {selectedPlace.countryCode}
                </button>
              )}
            </div>
          </label>

          {partialCoverageWarning && (
            <div className="warn-box">{partialCoverageWarning}</div>
          )}

          {hasNc && (
            <div className="warn-box">
              Non-commercial datasets enabled. Do not distribute commercially.
            </div>
          )}

          <button className="btn" onClick={handleBuild} disabled={busy}>
            <Hammer size={15} /> Build World
          </button>

          <div className="divider" />

          <label className="field">
            Target Exporter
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
                Truck Sim Target
                <select value={gameTarget} onChange={(e) => setGameTarget(e.target.value as "ets2" | "ats")}>
                  <option value="ets2">Euro Truck Simulator 2 (ETS2)</option>
                  <option value="ats">American Truck Simulator (ATS)</option>
                </select>
              </label>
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

          {!hasFreshBuild && (
            <div style={{ fontSize: 11, color: "#d6a45c", marginBottom: 6 }}>
              {lastBuildKey
                ? "Selection or settings changed — rebuild world before exporting."
                : "Build a world before exporting or installing mods."}
            </div>
          )}

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
            <button className="btn secondary" onClick={handleProbe} disabled={busy}>
              Probe
            </button>
            <button
              className="btn"
              onClick={handleExport}
              disabled={busy || !hasFreshBuild}
              title={hasFreshBuild ? "Export built world" : "Click Build World first"}
            >
              <Play size={14} /> Export Mod
            </button>
          </div>

          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
            <button
              className="btn secondary"
              onClick={() =>
                openExportFolder(projectId)
                  .then((ev) => setStatusLine(ev.message))
                  .catch((err) => setStatusLine(`Open folder error: ${String(err)}`))
              }
              disabled={busy}
            >
              <FolderOpen size={14} /> Output Folder
            </button>
            <button
              className="btn secondary"
              onClick={() =>
                installEts2Mod(projectId, gameTarget, dlcMode, perfTier)
                  .then((ev) => setStatusLine(ev.message))
                  .catch((err) => setStatusLine(`Install error: ${String(err)}`))
              }
              disabled={busy || selectedPlugin !== "scs" || !hasExportedCurrentGame}
              title={
                hasExportedCurrentGame
                  ? `Install verified ${gameTarget.toUpperCase()} archive`
                  : `Export for ${gameTarget.toUpperCase()} (${dlcMode}/${perfTier}) first`
              }
            >
              Copy to {gameTarget.toUpperCase()}
            </button>
          </div>

          <button
            className="btn secondary"
            onClick={() =>
              launchEts2Editor(projectId, gameTarget, dlcMode, perfTier)
                .then((ev) => setStatusLine(ev.message))
                .catch((err) => setStatusLine(`Launch ${gameTarget.toUpperCase()} error: ${String(err)}`))
            }
            disabled={busy || selectedPlugin !== "scs" || !hasExportedCurrentGame}
          >
            Launch {gameTarget.toUpperCase()} Editor
          </button>

          {attribution.length > 0 && (
            <div style={{ fontSize: 11, color: "#8f9d96" }}>
              Licenses: {attribution.map((a) => a.dataset).join(", ")}
            </div>
          )}
        </div>
      </aside>

      <footer className="statusbar">
        <div className="status-pill">
          <span className="dot-ok" />
          <span>{probeInfo ? probeInfo.message : "Local Studio Connected"}</span>
        </div>
        <div className="mono">{statusLine}</div>
      </footer>
    </div>
  );
}
