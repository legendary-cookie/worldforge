import { useEffect, useMemo, useRef, useState } from "react";
import {
  CaretLeft,
  CaretRight,
  Check,
  CheckCircle,
  Compass,
  Cube,
  DownloadSimple,
  FolderOpen,
  Hammer,
  MagnifyingGlass,
  MapTrifold,
  Moon,
  Play,
  RocketLaunch,
  SidebarSimple,
  SlidersHorizontal,
  SpinnerGap,
  Sun,
  WarningCircle,
  X,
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

const SCALE_OPTIONS: { id: ScaleMode; ratio: string; tag: string }[] = [
  { id: "OneToOne", ratio: "1:1", tag: "City" },
  { id: "OneToFive", ratio: "1:5", tag: "Region" },
  { id: "OneToTen", ratio: "1:10", tag: "Country" },
  { id: "OneToNineteen", ratio: "1:19", tag: "ETS2" },
];

const PRESET_OPTIONS: { id: DataPreset; label: string; spec: string }[] = [
  { id: "Fast", label: "Fast", spec: "64 DEM" },
  { id: "Balanced", label: "Balanced", spec: "96 DEM" },
  { id: "Ultra", label: "Ultra", spec: "128 DEM" },
];

const SECTOR_BUDGETS = [1, 4, 9, 16, 36, 64] as const;

type DataSourceKind = "live" | "pbf" | "demo";
type InspectorTab = "build" | "export";

function shortExporterName(p: PluginManifest): string {
  switch (p.id) {
    case "scs":
      return "ETS2 / ATS (TruckLib)";
    case "gltf":
      return "glTF / GLB";
    case "beamng":
      return "BeamNG";
    case "minecraft":
      return "Minecraft";
    case "fs25":
      return "Farming Sim";
    default:
      return p.name;
  }
}

function exporterExtension(id: string): string {
  switch (id) {
    case "scs":
      return ".scs";
    case "gltf":
      return ".glb";
    case "beamng":
      return ".zip";
    case "minecraft":
      return ".mca";
    case "fs25":
      return ".zip";
    default:
      return "mod";
  }
}

export default function App() {
  const [theme, setTheme] = useState<"dark" | "light">("dark");
  const [viewMode, setViewMode] = useState<"2d" | "3d">("2d");
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>("build");
  const [leftHudOpen, setLeftHudOpen] = useState(true);
  const [rightHudOpen, setRightHudOpen] = useState(true);
  const [wsConnected, setWsConnected] = useState(false);

  const [scopeTab, setScopeTab] = useState<AtlasScope>("city");
  const [searchQuery, setSearchQuery] = useState("");
  const [searchingRemote, setSearchingRemote] = useState(false);
  const [remoteResults, setRemoteResults] = useState<AtlasPlace[]>([]);
  const [selectedPlaces, setSelectedPlaces] = useState<AtlasPlace[]>([
    ATLAS_PLACES.find((p) => p.id === "zurich") ?? ATLAS_PLACES[0],
  ]);

  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const mergedSelection = useMemo(
    () => mergePlaceBboxes(selectedPlaces),
    [selectedPlaces]
  );
  const selectedPlace = useMemo<AtlasPlace>(
    () => ({
      id: selectedPlaces.map((p) => p.id).join("_") || "zurich",
      name: mergedSelection.name,
      scope:
        selectedPlaces.length > 1
          ? "region"
          : (selectedPlaces[0]?.scope ?? "city"),
      countryCode:
        mergedSelection.countryCodes.length === 1
          ? mergedSelection.countryCodes[0]
          : undefined,
      areaKm2: selectedPlaces.reduce((acc, p) => acc + p.areaKm2, 0),
      recommendedScale:
        selectedPlaces.length > 1
          ? "OneToTen"
          : (selectedPlaces[0]?.recommendedScale ?? "OneToOne"),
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
  const [sourceKind, setSourceKind] = useState<DataSourceKind>("live");
  const [maxTiles, setMaxTiles] = useState(4);

  const [supportedGeofabrik, setSupportedGeofabrik] = useState<string[]>([]);
  const [plugins, setPlugins] = useState<PluginManifest[]>([]);
  const [selectedPlugin, setSelectedPlugin] = useState("gltf");
  const [dlcMode, setDlcMode] = useState("base");
  const [perfTier, setPerfTier] = useState("balanced");
  const [gameTarget, setGameTarget] = useState<"ets2" | "ats">("ets2");

  const [busy, setBusy] = useState(false);
  const [busyLabel, setBusyLabel] = useState("Working...");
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

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  // Keyboard shortcuts: 1 -> 2D Atlas, 2 -> 3D Preview, / -> Search
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const target = e.target as HTMLElement | null;
      const inInput =
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.tagName === "BUTTON" ||
          target.isContentEditable);
      if (inInput) return;
      if (e.key === "1") {
        setViewMode("2d");
      } else if (e.key === "2") {
        setViewMode("3d");
      } else if (e.key === "/") {
        e.preventDefault();
        setLeftHudOpen(true);
        searchInputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const effectivePbfPath = sourceKind === "pbf" ? pbfPath.trim() : "";
  const missingPbfPath = sourceKind === "pbf" && effectivePbfPath.length === 0;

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
        effectivePbfPath,
      ]),
    [projectId, selectedPlace.bbox, scale, preset, maxTiles, offlineDemo, effectivePbfPath]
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
    ? "Synthetic Demo"
    : sourceKind === "pbf"
      ? effectivePbfPath
        ? effectivePbfPath.split(/[/\\]/).pop() ?? "Local PBF"
        : "PBF Not Set"
      : "Live OSM + DEM";
  const activeSourceClass = offlineDemo
    ? "demo"
    : sourceKind === "pbf"
      ? missingPbfPath
        ? "demo"
        : "pbf"
      : "live";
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
        setWsConnected(true);
      };
      ws.onmessage = (ev) => {
        if (ev.data !== "connected") {
          setStatusLine(String(ev.data));
        }
      };
      ws.onclose = () => {
        setWsConnected(false);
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
      setSearchingRemote(false);
      return;
    }
    setSearchingRemote(true);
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
        })
        .finally(() => {
          if (!controller.signal.aborted) {
            setSearchingRemote(false);
          }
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
    if (sourceKind === "pbf") setSourceKind("live");
    setExportedScsKeys([]);
    setPartialCoverageWarning(null);
    setStatusLine(
      `Selected ${place.name} (${place.scope}) · ${formatScale(place.recommendedScale)}`
    );
  };

  const togglePlace = (place: AtlasPlace) => {
    setPbfPath("");
    if (sourceKind === "pbf") setSourceKind("live");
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

  const handleSourceChange = (next: DataSourceKind) => {
    setSourceKind(next);
    setOfflineDemo(next === "demo");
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
    setBusyLabel("Building Sectors...");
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
        pbf_path: effectivePbfPath || undefined,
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
      setInspectorTab("export");
      const demTag = res.dem_resolution
        ? `${res.dem_resolution}×${res.dem_resolution} DEM`
        : "DEM";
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
    setBusyLabel("Probing...");
    try {
      const ev = await probePlugin(selectedPlugin, gameTarget);
      setProbeInfo(ev);
      setStatusLine(
        `Probe (${selectedPlugin}${selectedPlugin === "scs" ? `/${gameTarget.toUpperCase()}` : ""}): ${ev.message}`
      );
    } catch (err) {
      setStatusLine(`Probe error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async () => {
    setBusy(true);
    setBusyLabel("Exporting Mod...");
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

  const handleDownloadGeofabrik = () => {
    if (!selectedPlace.countryCode) return;
    setBusy(true);
    setBusyLabel(`Downloading ${selectedPlace.countryCode}...`);
    downloadGeofabrikPbf(selectedPlace.countryCode)
      .then((r) => {
        setPbfPath(r.path);
        setSourceKind("pbf");
        setOfflineDemo(false);
        setStatusLine(
          `Geofabrik ${selectedPlace.countryCode} ready (${(r.bytes / 1048576).toFixed(1)} MB)`
        );
      })
      .catch((err) => setStatusLine(`PBF download error: ${String(err)}`))
      .finally(() => setBusy(false));
  };

  const sessionToken = getSessionToken();
  const glbUrl =
    glbVersion > 0 && builtProjectId
      ? `/api/projects/${encodeURIComponent(builtProjectId)}/tiles/${activeTile}/preview.glb?t=${glbVersion}${
          sessionToken ? `&token=${encodeURIComponent(sessionToken)}` : ""
        }`
      : null;

  const toggleAllHuds = () => {
    const next = !(leftHudOpen && rightHudOpen);
    setLeftHudOpen(next);
    setRightHudOpen(next);
  };

  return (
    <div className="studio-root">
      <header className="topbar">
        <div className="brand">
          <div className="brand-mark" aria-hidden="true">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none">
              <path
                d="M12 2.5L21 7.5V16.5L12 21.5L3 16.5V7.5L12 2.5Z"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinejoin="round"
              />
              <path
                d="M3.5 8L12 12.6L20.5 8M12 12.6V21"
                stroke="currentColor"
                strokeWidth="1.6"
                strokeLinecap="round"
              />
              <circle cx="12" cy="7.5" r="2" fill="currentColor" />
            </svg>
          </div>
          <div className="brand-title">
            <span className="brand-name">WorldForge</span>
            <span className="brand-tag">Studio</span>
          </div>
        </div>

        <button
          type="button"
          className="breadcrumb-pill"
          onClick={() => {
            setLeftHudOpen(true);
            searchInputRef.current?.focus();
          }}
          title="Focus Atlas search (/)"
        >
          <Compass size={14} weight="bold" style={{ color: "var(--accent)", flexShrink: 0 }} />
          <span className="breadcrumb-scope">{selectedPlace.scope}</span>
          <span className="breadcrumb-sep">/</span>
          <span className="breadcrumb-place">{selectedPlace.name}</span>
          <span className="scale-badge">{formatScale(scale)}</span>
        </button>

        <div className="topbar-right">
          <div className="mode-tabs" role="tablist" aria-label="Viewport mode">
            <button
              type="button"
              role="tab"
              aria-selected={viewMode === "2d"}
              className={`tab-btn ${viewMode === "2d" ? "active" : ""}`}
              onClick={() => setViewMode("2d")}
              title="2D Topographic Atlas (1)"
            >
              <MapTrifold size={15} weight={viewMode === "2d" ? "fill" : "regular"} />
              2D Atlas
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={viewMode === "3d"}
              className={`tab-btn ${viewMode === "3d" ? "active" : ""}`}
              onClick={() => setViewMode("3d")}
              title="3D Terrain Preview (2)"
            >
              <Cube size={15} weight={viewMode === "3d" ? "fill" : "regular"} />
              3D Preview
            </button>
          </div>

          <button
            type="button"
            className={`icon-btn ${leftHudOpen || rightHudOpen ? "active" : ""}`}
            onClick={toggleAllHuds}
            title={leftHudOpen && rightHudOpen ? "Hide HUD panels" : "Show HUD panels"}
            aria-label={leftHudOpen && rightHudOpen ? "Hide HUD panels" : "Show HUD panels"}
          >
            <SidebarSimple size={16} />
          </button>

          <button
            type="button"
            className="icon-btn"
            onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
            title={theme === "dark" ? "Switch to Daylight Atlas" : "Switch to Dark Observatory"}
            aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
          >
            {theme === "dark" ? <Sun size={16} /> : <Moon size={16} />}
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
            theme={theme}
            leftHudOpen={leftHudOpen}
            rightHudOpen={rightHudOpen}
            onMapClick={handleMapClick}
          />
        ) : (
          <Viewport3D
            glbUrl={glbUrl}
            tiles={builtTiles}
            activeTile={activeTile}
            theme={theme}
            busy={busy}
            selectionName={selectedPlace.name}
            onSelectTile={(t) => {
              setActiveTile(t);
              setGlbVersion(Date.now());
            }}
            onQuickBuild={handleBuild}
            onBackToAtlas={() => setViewMode("2d")}
          />
        )}
      </main>

      {!leftHudOpen && (
        <button
          type="button"
          className="hud-reopen hud-reopen-left"
          onClick={() => setLeftHudOpen(true)}
          aria-label="Open Atlas panel"
        >
          <Compass size={14} />
          Atlas
          <CaretRight size={13} />
        </button>
      )}

      {!rightHudOpen && (
        <button
          type="button"
          className="hud-reopen hud-reopen-right"
          onClick={() => setRightHudOpen(true)}
          aria-label="Open Inspector panel"
        >
          <CaretLeft size={13} />
          <SlidersHorizontal size={14} />
          Studio
        </button>
      )}

      <aside
        className={`hud-panel hud-left ${leftHudOpen ? "" : "collapsed"}`}
        aria-label="Atlas Explorer"
        aria-hidden={!leftHudOpen}
        inert={!leftHudOpen || undefined}
      >
        <div className="hud-header">
          <div className="hud-title-group">
            <Compass size={15} style={{ color: "var(--accent)" }} />
            <span className="hud-title">World Atlas</span>
            <span className="hud-count">{visiblePlaces.length}</span>
          </div>
          <button
            type="button"
            className="hud-close-btn"
            onClick={() => setLeftHudOpen(false)}
            title="Collapse Atlas panel"
            aria-label="Collapse Atlas panel"
          >
            <CaretLeft size={14} />
          </button>
        </div>

        <div className="hud-scroll">
          <div className="search-wrap">
            <span className="search-icon" aria-hidden="true">
              {searchingRemote ? (
                <SpinnerGap size={15} className="spin" />
              ) : (
                <MagnifyingGlass size={15} />
              )}
            </span>
            <input
              ref={searchInputRef}
              type="text"
              className="search-input"
              placeholder="Search any place worldwide..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
            {searchQuery && (
              <button
                type="button"
                className="search-clear"
                onClick={() => setSearchQuery("")}
                aria-label="Clear search"
              >
                <X size={12} />
              </button>
            )}
          </div>

          {searchQuery.trim().length < 2 && (
            <div className="segmented-track cols-4" role="tablist" aria-label="Geographic scope">
              {SCOPE_TABS.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  role="tab"
                  aria-selected={scopeTab === tab.id}
                  className={`segmented-btn ${scopeTab === tab.id ? "active" : ""}`}
                  onClick={() => setScopeTab(tab.id)}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          )}

          {selectedPlaces.length > 1 && (
            <div className="multi-bar">
              {selectedPlaces.map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className="multi-chip"
                  onClick={() => togglePlace(p)}
                  title="Remove from merged region"
                >
                  {p.name}
                  <X size={11} />
                </button>
              ))}
            </div>
          )}

          <div className="place-list">
            {visiblePlaces.length === 0 ? (
              <div className="empty-hint">
                No matching locations found. Try another city, region, or click directly on the 2D map.
              </div>
            ) : (
              visiblePlaces.map((place) => {
                const isSelected = selectedPlaces.some((p) => p.id === place.id);
                return (
                  <div
                    key={place.id}
                    className={`place-item ${isSelected ? "active" : ""}`}
                  >
                    <button
                      type="button"
                      className="place-select-btn"
                      onClick={() => selectPlace(place)}
                    >
                      <span className="place-name">{place.name}</span>
                      <span className="place-sub">
                        {place.areaKm2 > 0
                          ? `${place.areaKm2.toLocaleString()} km²`
                          : place.scope}
                        {place.parent ? ` · ${place.parent}` : ""}
                      </span>
                    </button>
                    <div className="place-actions">
                      <span className="scale-badge">
                        {formatScale(place.recommendedScale)}
                      </span>
                      <button
                        type="button"
                        className={`place-add-btn ${isSelected ? "selected" : ""}`}
                        onClick={() => togglePlace(place)}
                        title={
                          isSelected
                            ? "Selected (click to remove in multi-select)"
                            : "Combine into multi-region selection"
                        }
                        aria-label={
                          isSelected
                            ? `Remove ${place.name} from selection`
                            : `Add ${place.name} to selection`
                        }
                      >
                        {isSelected ? <Check size={12} weight="bold" /> : "+"}
                      </button>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </div>
      </aside>

      <aside
        className={`hud-panel hud-right ${rightHudOpen ? "" : "collapsed"}`}
        aria-label="Build and Export Inspector"
        aria-hidden={!rightHudOpen}
        inert={!rightHudOpen || undefined}
      >
        <div className="hud-header">
          <div className="hud-title-group">
            <SlidersHorizontal size={15} style={{ color: "var(--accent)" }} />
            <span className="hud-title">Studio Inspector</span>
          </div>
          <button
            type="button"
            className="hud-close-btn"
            onClick={() => setRightHudOpen(false)}
            title="Collapse Inspector panel"
            aria-label="Collapse Inspector panel"
          >
            <CaretRight size={14} />
          </button>
        </div>

        <div className="hud-scroll">
          {/* Region Telemetry Card */}
          <section className="telemetry-card" aria-label="Selection telemetry">
            <div className="telemetry-head">
              <span className="telemetry-place">{selectedPlace.name}</span>
              <span className={`source-chip ${activeSourceClass}`}>
                {activeSourceLabel}
              </span>
            </div>

            <div className="telemetry-grid">
              <div className="telemetry-metric">
                <span className="metric-label">Scaled Footprint</span>
                <span className="metric-value">
                  {gridStats.widthKm.toFixed(0)} × {gridStats.heightKm.toFixed(0)} km
                </span>
              </div>
              <div className="telemetry-metric">
                <span className="metric-label">Planned Sectors</span>
                <span className="metric-value">
                  {plannedSectors} / {gridStats.totalSectors.toLocaleString()}
                </span>
              </div>
            </div>

            <div className="coverage-row">
              <div className="coverage-meta">
                <span>Build Coverage</span>
                <span className="mono">
                  {coveragePct >= 1
                    ? `${coveragePct.toFixed(1)}%`
                    : `${coveragePct.toFixed(3)}%`}
                </span>
              </div>
              <div className="coverage-track">
                <div
                  className={`coverage-fill ${coveragePct < 100 ? "partial" : ""}`}
                  style={{ width: `${Math.max(coveragePct, 3)}%` }}
                />
              </div>
            </div>
          </section>

          {/* Two-Phase Studio Stepper */}
          <div className="step-tabs" role="tablist" aria-label="Studio workflow">
            <button
              type="button"
              role="tab"
              aria-selected={inspectorTab === "build"}
              className={`step-tab ${inspectorTab === "build" ? "active" : ""} ${hasFreshBuild ? "done" : ""}`}
              onClick={() => setInspectorTab("build")}
            >
              <span className="step-num">
                {hasFreshBuild ? <Check size={11} weight="bold" /> : "1"}
              </span>
              Build World
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={inspectorTab === "export"}
              className={`step-tab ${inspectorTab === "export" ? "active" : ""}`}
              onClick={() => setInspectorTab("export")}
            >
              <span className="step-num">2</span>
              Export Mod
            </button>
          </div>

          {inspectorTab === "build" ? (
            <>
              <div className="field-group">
                <div className="field-head">
                  <span>Map Scale</span>
                  <span className="field-hint">{formatScale(scale)}</span>
                </div>
                <div className="scale-grid">
                  {SCALE_OPTIONS.map((opt) => (
                    <button
                      key={opt.id}
                      type="button"
                      aria-pressed={scale === opt.id}
                      className={`scale-option ${scale === opt.id ? "active" : ""}`}
                      onClick={() => setScale(opt.id)}
                    >
                      <span className="scale-option-ratio">{opt.ratio}</span>
                      <span className="scale-option-tag">{opt.tag}</span>
                    </button>
                  ))}
                </div>
              </div>

              <div className="field-group">
                <div className="field-head">
                  <span>Terrain & Vector Detail</span>
                  <span className="field-hint">{preset}</span>
                </div>
                <div className="preset-grid">
                  {PRESET_OPTIONS.map((opt) => (
                    <button
                      key={opt.id}
                      type="button"
                      aria-pressed={preset === opt.id}
                      className={`preset-card ${preset === opt.id ? "active" : ""}`}
                      onClick={() => setPreset(opt.id)}
                    >
                      <span className="preset-name">{opt.label}</span>
                      <span className="preset-spec">{opt.spec}</span>
                    </button>
                  ))}
                </div>
              </div>

              <div className="field-group">
                <div className="field-head">
                  <span>Sector Budget</span>
                  <span className="field-hint">
                    {maxTiles === 1 ? "4 × 4 km" : `up to ${maxTiles} sectors`}
                  </span>
                </div>
                <div className="sector-grid">
                  {SECTOR_BUDGETS.map((n) => (
                    <button
                      key={n}
                      type="button"
                      aria-pressed={maxTiles === n}
                      className={`sector-btn ${maxTiles === n ? "active" : ""}`}
                      onClick={() => setMaxTiles(n)}
                    >
                      {n}
                    </button>
                  ))}
                </div>
              </div>

              <div className="field-group">
                <div className="field-head">
                  <span>Data Source</span>
                </div>
                <div className="segmented-track cols-3">
                  <button
                    type="button"
                    aria-pressed={sourceKind === "live"}
                    className={`segmented-btn ${sourceKind === "live" ? "active" : ""}`}
                    onClick={() => handleSourceChange("live")}
                  >
                    Live OSM
                  </button>
                  <button
                    type="button"
                    aria-pressed={sourceKind === "pbf"}
                    className={`segmented-btn ${sourceKind === "pbf" ? "active" : ""}`}
                    onClick={() => handleSourceChange("pbf")}
                  >
                    Local PBF
                  </button>
                  <button
                    type="button"
                    aria-pressed={sourceKind === "demo"}
                    className={`segmented-btn ${sourceKind === "demo" ? "active" : ""}`}
                    onClick={() => handleSourceChange("demo")}
                  >
                    Demo
                  </button>
                </div>

                {sourceKind === "pbf" && (
                  <div className="pbf-row">
                    <input
                      type="text"
                      className="text-input mono"
                      placeholder="C:\maps\region-latest.osm.pbf"
                      value={pbfPath}
                      onChange={(e) => setPbfPath(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn secondary compact"
                      disabled={busy}
                      onClick={() =>
                        pickPbfFile().then((r) => {
                          if (r.path) setPbfPath(r.path);
                        })
                      }
                    >
                      Browse
                    </button>
                  </div>
                )}

                {missingPbfPath && (
                  <div className="banner warn">
                    <WarningCircle size={15} weight="fill" />
                    <span>Choose a local .osm.pbf extract or switch to Live OSM before building.</span>
                  </div>
                )}

                {canDownloadGeofabrik && sourceKind !== "demo" && (
                  <button
                    type="button"
                    className="btn secondary"
                    disabled={busy}
                    onClick={handleDownloadGeofabrik}
                  >
                    <DownloadSimple size={14} />
                    Fetch Geofabrik {selectedPlace.countryCode} Extract (.pbf)
                  </button>
                )}
              </div>

              {gridStats.totalSectors > maxTiles && (
                <div className="banner warn">
                  <WarningCircle size={15} weight="fill" />
                  <span>
                    Regional sample: {plannedSectors} of{" "}
                    {gridStats.totalSectors.toLocaleString()} sectors (
                    {coveragePct >= 1
                      ? `${coveragePct.toFixed(1)}%`
                      : `${coveragePct.toFixed(3)}%`}
                    ). Increase budget for wider coverage.
                  </span>
                </div>
              )}

              {partialCoverageWarning && (
                <div className="banner warn">
                  <WarningCircle size={15} weight="fill" />
                  <span>{partialCoverageWarning}</span>
                </div>
              )}

              {hasNc && (
                <div className="banner warn">
                  <WarningCircle size={15} weight="fill" />
                  <span>
                    Non-commercial datasets enabled. Do not distribute commercially.
                  </span>
                </div>
              )}
            </>
          ) : (
            <>
              {hasFreshBuild ? (
                <div className="banner ok">
                  <CheckCircle size={15} weight="fill" />
                  <span>
                    Build ready ({builtTiles.length} sector
                    {builtTiles.length === 1 ? "" : "s"}).
                  </span>
                  {viewMode !== "3d" && (
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => setViewMode("3d")}
                    >
                      View 3D
                    </button>
                  )}
                </div>
              ) : (
                <div className="banner warn">
                  <WarningCircle size={15} weight="fill" />
                  <span>
                    {lastBuildKey
                      ? "Settings changed. Rebuild before exporting."
                      : "Build a world before exporting mods."}
                  </span>
                  <button
                    type="button"
                    className="banner-action"
                    onClick={() => setInspectorTab("build")}
                  >
                    Build
                  </button>
                </div>
              )}

              <div className="field-group">
                <div className="field-head">
                  <span>Target Exporter</span>
                  <span className="field-hint">{plugins.length} installed</span>
                </div>
                <div className="exporter-list">
                  {[...plugins]
                    .sort((a, b) => (a.id === "scs" ? -1 : b.id === "scs" ? 1 : 0))
                    .map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        aria-pressed={selectedPlugin === p.id}
                        className={`exporter-card ${selectedPlugin === p.id ? "active" : ""} ${p.id === "scs" ? "span-full" : ""}`}
                        onClick={() => setSelectedPlugin(p.id)}
                        title={p.name}
                      >
                        <span className="exporter-name">{shortExporterName(p)}</span>
                        <span className="exporter-ext">{exporterExtension(p.id)}</span>
                      </button>
                    ))}
                </div>
              </div>

              {selectedPlugin === "scs" && (
                <>
                  <div className="field-group">
                    <div className="field-head">
                      <span>Truck Simulator Target</span>
                    </div>
                    <div className="segmented-track cols-2">
                      <button
                        type="button"
                        aria-pressed={gameTarget === "ets2"}
                        className={`segmented-btn ${gameTarget === "ets2" ? "active-accent" : ""}`}
                        onClick={() => setGameTarget("ets2")}
                      >
                        ETS2 (Europe)
                      </button>
                      <button
                        type="button"
                        aria-pressed={gameTarget === "ats"}
                        className={`segmented-btn ${gameTarget === "ats" ? "active-accent" : ""}`}
                        onClick={() => setGameTarget("ats")}
                      >
                        ATS (America)
                      </button>
                    </div>
                  </div>

                  <div className="field-group">
                    <div className="field-head">
                      <span>Asset Compatibility</span>
                    </div>
                    <div className="segmented-track cols-2">
                      <button
                        type="button"
                        aria-pressed={dlcMode === "base"}
                        className={`segmented-btn ${dlcMode === "base" ? "active" : ""}`}
                        onClick={() => setDlcMode("base")}
                      >
                        Base Game Only
                      </button>
                      <button
                        type="button"
                        aria-pressed={dlcMode === "owned"}
                        className={`segmented-btn ${dlcMode === "owned" ? "active" : ""}`}
                        onClick={() => setDlcMode("owned")}
                      >
                        Owned DLCs
                      </button>
                    </div>
                  </div>

                  <div className="field-group">
                    <div className="field-head">
                      <span>Performance Tier</span>
                    </div>
                    <div className="segmented-track cols-3">
                      <button
                        type="button"
                        aria-pressed={perfTier === "ultra-light"}
                        className={`segmented-btn ${perfTier === "ultra-light" ? "active" : ""}`}
                        onClick={() => setPerfTier("ultra-light")}
                      >
                        Ultra-Light
                      </button>
                      <button
                        type="button"
                        aria-pressed={perfTier === "balanced"}
                        className={`segmented-btn ${perfTier === "balanced" ? "active" : ""}`}
                        onClick={() => setPerfTier("balanced")}
                      >
                        Balanced
                      </button>
                      <button
                        type="button"
                        aria-pressed={perfTier === "high"}
                        className={`segmented-btn ${perfTier === "high" ? "active" : ""}`}
                        onClick={() => setPerfTier("high")}
                      >
                        High
                      </button>
                    </div>
                  </div>
                </>
              )}

              {attribution.length > 0 && (
                <div className="license-note">
                  Datasets: {attribution.map((a) => a.dataset).join(" · ")}
                </div>
              )}
            </>
          )}
        </div>

        <div className="hud-footer">
          {inspectorTab === "build" ? (
            <button
              type="button"
              className="btn"
              onClick={handleBuild}
              disabled={busy || missingPbfPath}
              title={missingPbfPath ? "Select a local .osm.pbf file first" : undefined}
            >
              {busy ? (
                <SpinnerGap size={15} className="spin" />
              ) : (
                <Hammer size={15} weight="bold" />
              )}
              {busy ? busyLabel : hasFreshBuild ? "Rebuild World" : "Build World"}
            </button>
          ) : (
            <>
              <div className="btn-row-2">
                <button
                  type="button"
                  className="btn secondary"
                  onClick={handleProbe}
                  disabled={busy}
                >
                  Probe Game
                </button>
                <button
                  type="button"
                  className="btn"
                  onClick={handleExport}
                  disabled={busy || !hasFreshBuild}
                  title={hasFreshBuild ? "Export built world" : "Build World first"}
                >
                  {busy ? (
                    <SpinnerGap size={14} className="spin" />
                  ) : (
                    <Play size={14} weight="fill" />
                  )}
                  Export Mod
                </button>
              </div>

              <div className="btn-row-2">
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() =>
                    openExportFolder(projectId)
                      .then((ev) => setStatusLine(ev.message))
                      .catch((err) => setStatusLine(`Open folder error: ${String(err)}`))
                  }
                  disabled={busy}
                >
                  <FolderOpen size={14} />
                  Output Folder
                </button>
                <button
                  type="button"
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

              {selectedPlugin === "scs" && (
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() =>
                    launchEts2Editor(projectId, gameTarget, dlcMode, perfTier)
                      .then((ev) => setStatusLine(ev.message))
                      .catch((err) =>
                        setStatusLine(`Launch ${gameTarget.toUpperCase()} error: ${String(err)}`)
                      )
                  }
                  disabled={busy || !hasExportedCurrentGame}
                >
                  <RocketLaunch size={14} />
                  Launch {gameTarget.toUpperCase()} Map Editor
                </button>
              )}
            </>
          )}
        </div>
      </aside>

      <footer className="statusbar">
        <div className="status-left">
          <div className="status-pill">
            <span className={wsConnected ? "dot-ok" : "dot-warn"} />
            <span>
              {probeInfo
                ? probeInfo.message
                : wsConnected
                  ? "Local Studio Connected"
                  : "Connecting to Local Engine..."}
            </span>
          </div>
        </div>
        <div className="status-feed">
          {busy && <SpinnerGap size={12} className="spin" style={{ color: "var(--accent)" }} />}
          <span className="status-feed-text">{statusLine}</span>
        </div>
      </footer>
    </div>
  );
}
