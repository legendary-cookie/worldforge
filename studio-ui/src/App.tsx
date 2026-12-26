import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowsClockwise,
  CaretLeft,
  CaretRight,
  Check,
  CheckCircle,
  Compass,
  Copy,
  Cube,
  DownloadSimple,
  Export,
  FolderOpen,
  Hammer,
  House,
  ListBullets,
  MagnifyingGlass,
  MapPin,
  MapTrifold,
  Moon,
  Path as PathIcon,
  Play,
  RocketLaunch,
  ShieldCheck,
  SidebarSimple,
  SlidersHorizontal,
  SpinnerGap,
  Stop,
  Sun,
  Trash,
  WarningCircle,
  X,
} from "@phosphor-icons/react";
import {
  AttributionEntry,
  DataPreset,
  PluginEvent,
  PluginManifest,
  ProgressFrame,
  ProjectSummary,
  ScaleMode,
  ValidationReport,
  buildProject,
  cancelBuild,
  createEts2Profile,
  deleteProject,
  downloadGeofabrikPbf,
  exportHaulpackManifest,
  exportProject,
  getJobWsUrl,
  getProjectValidation,
  getSessionToken,
  getSupportedGeofabrikCountries,
  installEts2Mod,
  launchEts2Editor,
  listPlugins,
  listProjects,
  openExportFolder,
  pickPbfFile,
  planAtlasRoute,
  probePlugin,
  searchAtlas,
  validateEts2EditorOneShot,
  verifyEts2GameLog,
} from "./api";
import {
  ATLAS_PLACES,
  AtlasPlace,
  AtlasScope,
  computeSectorGrid,
  mergePlaceBboxes,
  scaleDivisor,
} from "./data/atlas";
import MapPicker from "./components/MapPicker";
import {
  defaultBuildingBudgetForTier,
  estimateBuildingRetention,
  formatBytes,
  formatCertificationLabel,
  formatCustomPlaceName,
  formatScale,
  parseValidationReport,
  parseWsMessage,
  scaleAwareClickBbox,
  shortHash,
  slugify,
  summarizeValidationMetrics,
} from "./utils";

const Viewport3D = lazy(() => import("./components/Viewport3D"));
const ALL_SECTORS_TILE_ID = "__all__";
const LOG_RING_LIMIT = 100;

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

const MINECRAFT_SCALES = [1, 2, 4, 8] as const;
const SECTOR_BUDGETS = [1, 4, 9, 16, 36, 64] as const;
const BUILDING_BUDGET_PRESETS = [
  { value: 600, label: "600" },
  { value: 1800, label: "1.8k" },
  { value: 3500, label: "3.5k" },
  { value: 6000, label: "6k" },
] as const;

type DataSourceKind = "live" | "pbf" | "demo";
type InspectorTab = "build" | "export";
type LeftHudTab = "atlas" | "projects";

interface LogEntry {
  ts: string;
  message: string;
}

function formatNow(): string {
  return new Date().toLocaleTimeString([], {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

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

function makeBuildKey(
  projectId: string,
  bbox: [number, number, number, number],
  scale: ScaleMode,
  preset: DataPreset,
  maxTiles: number,
  offlineDemo: boolean,
  effectivePbfPath: string,
  homePin: { lat: number; lon: number; label: string } | null,
  routePoints: [number, number][] | null = null
): string {
  return JSON.stringify([
    projectId,
    bbox,
    scale,
    preset,
    maxTiles,
    offlineDemo,
    effectivePbfPath,
    homePin ? [homePin.lat, homePin.lon, homePin.label] : null,
    routePoints && routePoints.length >= 2
      ? shortHash(
          routePoints.map(([a, b]) => `${a.toFixed(5)},${b.toFixed(5)}`).join(";")
        )
      : null,
  ]);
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
  const [leftTab, setLeftTab] = useState<LeftHudTab>("atlas");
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

  const [savedProjects, setSavedProjects] = useState<ProjectSummary[]>([]);
  const [loadingProjects, setLoadingProjects] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [openedProjectId, setOpenedProjectId] = useState<string | null>(null);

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
  const [homeQuery, setHomeQuery] = useState("");
  const [homeSearching, setHomeSearching] = useState(false);
  const [homePin, setHomePin] = useState<{
    lat: number;
    lon: number;
    label: string;
  } | null>(null);
  const homeSearchAbortRef = useRef<AbortController | null>(null);
  const homeSearchSeqRef = useRef(0);

  const [routeFromQuery, setRouteFromQuery] = useState("");
  const [routeToQuery, setRouteToQuery] = useState("");
  const [routePlanning, setRoutePlanning] = useState(false);
  const routePlanAbortRef = useRef<AbortController | null>(null);
  const routePlanSeqRef = useRef(0);
  const [activeRoute, setActiveRoute] = useState<{
    fromLabel: string;
    toLabel: string;
    points: [number, number][];
    distanceKm: number;
    corridorTiles: number;
    estimatedTiles: number;
    usedLiveOsrm: boolean;
  } | null>(null);

  const [supportedGeofabrik, setSupportedGeofabrik] = useState<string[]>([]);
  const [plugins, setPlugins] = useState<PluginManifest[]>([]);
  const [selectedPlugin, setSelectedPlugin] = useState("gltf");
  const [dlcMode, setDlcMode] = useState("base");
  const [perfTier, setPerfTier] = useState("balanced");
  const [buildingBudget, setBuildingBudget] = useState<number>(1800);
  const [gameTarget, setGameTarget] = useState<"ets2" | "ats">("ets2");
  const [minecraftScale, setMinecraftScale] = useState<number>(4);

  const [busy, setBusy] = useState(false);
  const [busyLabel, setBusyLabel] = useState("Working...");
  const [activeBuildProjectId, setActiveBuildProjectId] = useState<string | null>(null);
  const activeBuildProjectIdRef = useRef<string | null>(null);
  const [progress, setProgress] = useState<ProgressFrame | null>(null);
  const [builtProjectId, setBuiltProjectId] = useState<string | null>(null);
  const [builtTiles, setBuiltTiles] = useState<string[]>([]);
  const [builtBuildingCount, setBuiltBuildingCount] = useState<number>(0);
  const [scsValidation, setScsValidation] = useState<ValidationReport | null>(null);
  const [driveDeliveryConfirmed, setDriveDeliveryConfirmed] = useState(false);
  const [saveReloadConfirmed, setSaveReloadConfirmed] = useState(false);
  const [activeTile, setActiveTile] = useState("t+0000+0000");
  const [glbVersion, setGlbVersion] = useState(0);
  const [lastBuildKey, setLastBuildKey] = useState<string | null>(null);
  const [lastExportedScsKey, setLastExportedScsKey] = useState<string | null>(null);
  const [partialCoverageWarning, setPartialCoverageWarning] = useState<string | null>(null);
  const [attribution, setAttribution] = useState<AttributionEntry[]>([]);
  const [hasNc, setHasNc] = useState(false);
  const [probeInfo, setProbeInfo] = useState<PluginEvent | null>(null);
  const [statusLine, setStatusLine] = useState("WorldForge Studio ready.");
  const [logOpen, setLogOpen] = useState(false);
  const [activityLog, setActivityLog] = useState<LogEntry[]>([
    { ts: formatNow(), message: "WorldForge Studio v0.11.0 ready." },
  ]);

  const reportStatus = useCallback((message: string) => {
    setStatusLine(message);
    setActivityLog((prev) => {
      const next = [...prev, { ts: formatNow(), message }];
      return next.length > LOG_RING_LIMIT ? next.slice(next.length - LOG_RING_LIMIT) : next;
    });
  }, []);

  const refreshProjects = useCallback(async () => {
    setLoadingProjects(true);
    try {
      const list = await listProjects();
      setSavedProjects(list);
    } catch {
      // Backend may be offline or restarting
    } finally {
      setLoadingProjects(false);
    }
  }, []);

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
        setLeftTab("atlas");
        searchInputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const effectivePbfPath = sourceKind === "pbf" ? pbfPath.trim() : "";
  const missingPbfPath = sourceKind === "pbf" && effectivePbfPath.length === 0;

  const projectId = useMemo(
    () => openedProjectId ?? slugify(selectedPlace.name, selectedPlace.bbox),
    [openedProjectId, selectedPlace.name, selectedPlace.bbox]
  );
  const gridStats = useMemo(
    () => computeSectorGrid(selectedPlace.bbox, scale),
    [selectedPlace.bbox, scale]
  );
  const desiredBuildKey = useMemo(
    () =>
      makeBuildKey(
        projectId,
        selectedPlace.bbox,
        scale,
        preset,
        maxTiles,
        offlineDemo,
        effectivePbfPath,
        homePin,
        activeRoute?.points ?? null
      ),
    [
      projectId,
      selectedPlace.bbox,
      scale,
      preset,
      maxTiles,
      offlineDemo,
      effectivePbfPath,
      homePin,
      activeRoute,
    ]
  );
  const hasFreshBuild = lastBuildKey !== null && lastBuildKey === desiredBuildKey;
  const currentScsExportKey = `${desiredBuildKey}|${gameTarget}|${dlcMode}|${perfTier}|${buildingBudget}`;
  const currentScsExportKeyRef = useRef(currentScsExportKey);
  currentScsExportKeyRef.current = currentScsExportKey;
  const selectedPlaceBboxRef = useRef(selectedPlace.bbox);
  selectedPlaceBboxRef.current = selectedPlace.bbox;
  const hasExportedCurrentGame =
    hasFreshBuild && lastExportedScsKey === currentScsExportKey;
  const plannedSectors = Math.min(gridStats.totalSectors, maxTiles);
  const buildingRetention = useMemo(
    () =>
      estimateBuildingRetention(
        builtBuildingCount,
        builtTiles.length || plannedSectors || 1,
        buildingBudget
      ),
    [builtBuildingCount, builtTiles.length, plannedSectors, buildingBudget]
  );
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
      .catch((err) => reportStatus(`Plugin discovery failed: ${String(err)}`));

    getSupportedGeofabrikCountries().then((codes) =>
      setSupportedGeofabrik(codes.map((c) => c.toUpperCase()))
    );

    void refreshProjects();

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
        const raw = String(ev.data);
        if (raw === "connected") return;
        const parsed = parseWsMessage(raw);
        if (
          parsed.progress &&
          (!parsed.progress.project_id ||
            parsed.progress.project_id === activeBuildProjectIdRef.current)
        ) {
          setProgress(parsed.progress);
        }
        reportStatus(parsed.text);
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
  }, [refreshProjects, reportStatus]);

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
              countryCode: item.country_code?.toUpperCase(),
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

  const cancelPendingHomeSearch = useCallback(() => {
    homeSearchSeqRef.current += 1;
    homeSearchAbortRef.current?.abort();
    homeSearchAbortRef.current = null;
    setHomeSearching(false);
  }, []);

  const cancelPendingRoutePlan = useCallback(() => {
    routePlanSeqRef.current += 1;
    routePlanAbortRef.current?.abort();
    routePlanAbortRef.current = null;
    setRoutePlanning(false);
  }, []);

  const selectPlace = (
    place: AtlasPlace,
    preserveScale = false,
    preserveHomePin = false,
    preserveRoute = false
  ) => {
    if (!preserveHomePin) {
      cancelPendingHomeSearch();
      setHomePin(null);
    }
    if (!preserveRoute) {
      cancelPendingRoutePlan();
      setActiveRoute(null);
    }
    setOpenedProjectId(null);
    setSelectedPlaces([place]);
    if (!preserveScale) {
      setScale(place.recommendedScale);
    }
    setPbfPath("");
    if (sourceKind === "pbf") setSourceKind("live");
    setLastExportedScsKey(null);
    setScsValidation(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
    setPartialCoverageWarning(null);
    const activeScale = preserveScale ? scale : place.recommendedScale;
    reportStatus(
      `Selected ${place.name} (${place.scope}) · ${formatScale(activeScale)}`
    );
  };

  const togglePlace = (place: AtlasPlace) => {
    cancelPendingHomeSearch();
    cancelPendingRoutePlan();
    setHomePin(null);
    setActiveRoute(null);
    setOpenedProjectId(null);
    setPbfPath("");
    if (sourceKind === "pbf") setSourceKind("live");
    setLastExportedScsKey(null);
    setScsValidation(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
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
    setOpenedProjectId(null);
    setSourceKind(next);
    setOfflineDemo(next === "demo");
  };

  const applyHomePin = (lat: number, lon: number, label: string) => {
    const cleanLabel = label.trim().slice(0, 48) || "My Home";
    setHomePin({ lat, lon, label: cleanLabel });
    setScsValidation(null);
    setLastExportedScsKey(null);
    const [south, west, north, east] = selectedPlaceBboxRef.current;
    const insideCurrent =
      lat >= south && lat <= north && lon >= west && lon <= east;
    if (!insideCurrent) {
      const bbox = scaleAwareClickBbox(lat, lon, "OneToOne");
      const custom: AtlasPlace = {
        id: `home_${lat.toFixed(4)}_${lon.toFixed(4)}`,
        // Privacy (P0-02): keep public project/export name neutral rather than embedding street-level lat/lon!
        name: cleanLabel,
        scope: "city",
        areaKm2: 16,
        recommendedScale: "OneToOne",
        bbox,
        center: [lat, lon],
      };
      setScale("OneToOne");
      selectPlace(custom, true, true);
    }
    reportStatus(
      `Home spawn pinned ("${cleanLabel}") — starter garage & truck spawn will anchor here.`
    );
  };

  const handlePinHomeAddress = async () => {
    if (busy || homeSearching) return;
    const q = homeQuery.trim();
    if (!q) return;
    cancelPendingHomeSearch();
    const coordMatch = q.match(
      /^\s*(-?\d+(?:\.\d+)?)\s*[,;\s]\s*(-?\d+(?:\.\d+)?)\s*$/
    );
    if (coordMatch) {
      const lat = Number(coordMatch[1]);
      const lon = Number(coordMatch[2]);
      if (lat >= -85 && lat <= 85 && lon >= -180 && lon <= 180) {
        // Privacy (P0-02): never embed raw home coordinates in exported sign/mod/HaulPack labels!
        applyHomePin(lat, lon, "My Home");
        return;
      }
    }
    const seq = ++homeSearchSeqRef.current;
    const controller = new AbortController();
    homeSearchAbortRef.current = controller;
    setHomeSearching(true);
    try {
      const items = await searchAtlas(q, controller.signal);
      if (seq !== homeSearchSeqRef.current || controller.signal.aborted) return;
      if (items.length === 0) {
        reportStatus(
          `No address match for "${q}". Try a street + city or paste "lat, lon" coordinates.`
        );
        return;
      }
      const best = items[0];
      applyHomePin(best.center[0], best.center[1], best.name || "My Home");
    } catch (err) {
      if (seq !== homeSearchSeqRef.current || controller.signal.aborted) return;
      reportStatus(`Address lookup failed: ${String(err)}`);
    } finally {
      if (seq === homeSearchSeqRef.current) {
        homeSearchAbortRef.current = null;
        setHomeSearching(false);
      }
    }
  };

  const handleMapClick = (lat: number, lon: number) => {
    const bbox = scaleAwareClickBbox(lat, lon, scale);
    const sideKm = 4 * scaleDivisor(scale);
    const label = formatCustomPlaceName(lat, lon);
    const custom: AtlasPlace = {
      id: `custom_${lat.toFixed(4)}_${lon.toFixed(4)}`,
      name: label,
      scope: sideKm >= 40 ? "region" : "city",
      areaKm2: Math.round(sideKm * sideKm),
      recommendedScale: scale,
      bbox,
      center: [lat, lon],
    };
    selectPlace(custom, true);
  };

  const handleDrawBbox = (bbox: [number, number, number, number]) => {
    const [south, west, north, east] = bbox;
    const centerLat = (south + north) * 0.5;
    const centerLon = (west + east) * 0.5;
    const heightKm = Math.abs(north - south) * 111.32;
    const widthKm =
      Math.abs(east - west) * 111.32 * Math.max(Math.cos((centerLat * Math.PI) / 180), 0.1);
    const areaKm2 = Math.max(1, Math.round(widthKm * heightKm));
    const custom: AtlasPlace = {
      id: `box_${centerLat.toFixed(4)}_${centerLon.toFixed(4)}_${areaKm2}`,
      name: `Custom Box ${centerLat.toFixed(2)}°${centerLat >= 0 ? "N" : "S"}`,
      scope: areaKm2 > 5000 ? "region" : "city",
      areaKm2,
      recommendedScale: scale,
      bbox,
      center: [centerLat, centerLon],
    };
    selectPlace(custom, true);
    reportStatus(
      `Custom box selected (${widthKm.toFixed(1)} × ${heightKm.toFixed(1)} km · ${areaKm2.toLocaleString()} km²)`
    );
  };

  const resolvePointInput = async (
    raw: string,
    signal?: AbortSignal
  ): Promise<{ lat: number; lon: number; label: string } | null> => {
    const q = raw.trim();
    if (!q) return null;
    const coordMatch = q.match(
      /^\s*(-?\d+(?:\.\d+)?)\s*[,;\s]\s*(-?\d+(?:\.\d+)?)\s*$/
    );
    if (coordMatch) {
      const lat = Number(coordMatch[1]);
      const lon = Number(coordMatch[2]);
      if (lat >= -85 && lat <= 85 && lon >= -180 && lon <= 180) {
        return { lat, lon, label: `${lat.toFixed(3)}, ${lon.toFixed(3)}` };
      }
    }
    const items = await searchAtlas(q, signal);
    if (items.length === 0) return null;
    return {
      lat: items[0].center[0],
      lon: items[0].center[1],
      label: items[0].name || q,
    };
  };

  const handlePlanRoute = async () => {
    if (busy || routePlanning) return;
    if (!routeFromQuery.trim() || !routeToQuery.trim()) return;
    cancelPendingRoutePlan();
    const seq = ++routePlanSeqRef.current;
    const controller = new AbortController();
    routePlanAbortRef.current = controller;
    setRoutePlanning(true);
    try {
      const [fromPt, toPt] = await Promise.all([
        resolvePointInput(routeFromQuery, controller.signal),
        resolvePointInput(routeToQuery, controller.signal),
      ]);
      if (seq !== routePlanSeqRef.current || controller.signal.aborted) return;
      if (!fromPt || !toPt) {
        reportStatus(
          "Could not locate From or To address. Try city/landmark names or 'lat, lon' coordinates."
        );
        return;
      }
      const res = await planAtlasRoute(
        {
          from_lat: fromPt.lat,
          from_lon: fromPt.lon,
          to_lat: toPt.lat,
          to_lon: toPt.lon,
          scale,
          max_tiles: maxTiles,
        },
        controller.signal
      );
      if (seq !== routePlanSeqRef.current || controller.signal.aborted) return;
      const routeName = `${fromPt.label.slice(0, 18)} to ${toPt.label.slice(0, 18)}`;
      setActiveRoute({
        fromLabel: fromPt.label,
        toLabel: toPt.label,
        points: res.points,
        distanceKm: res.distance_km,
        corridorTiles: res.corridor_tiles,
        estimatedTiles: res.estimated_tiles,
        usedLiveOsrm: res.used_live_osrm,
      });
      const corridorPlace: AtlasPlace = {
        id: `route_${slugify(routeName, res.bbox)}`,
        name: routeName,
        scope: res.distance_km > 60 ? "region" : "city",
        areaKm2: Math.max(16, Math.round(res.corridor_tiles * 16)),
        recommendedScale: scale,
        bbox: res.bbox,
        center: [
          (res.bbox[0] + res.bbox[2]) * 0.5,
          (res.bbox[1] + res.bbox[3]) * 0.5,
        ],
      };
      setHomePin({
        lat: fromPt.lat,
        lon: fromPt.lon,
        label: fromPt.label.slice(0, 40),
      });
      selectPlace(corridorPlace, true, true, true);
      reportStatus(
        `Route corridor planned: ${fromPt.label} → ${toPt.label} (${res.distance_km.toFixed(1)} km · ${res.corridor_tiles}/${res.estimated_tiles} corridor sectors${res.used_live_osrm ? " · OSRM" : " · direct"})`
      );
    } catch (err) {
      if (seq !== routePlanSeqRef.current || controller.signal.aborted) return;
      reportStatus(`Route plan error: ${String(err)}`);
    } finally {
      if (seq === routePlanSeqRef.current) {
        routePlanAbortRef.current = null;
        setRoutePlanning(false);
      }
    }
  };

  const handleOpenProject = (proj: ProjectSummary) => {
    cancelPendingHomeSearch();
    cancelPendingRoutePlan();
    const fallbackBbox = scaleAwareClickBbox(proj.origin_lat, proj.origin_lon, proj.scale);
    const bbox = proj.bbox ?? fallbackBbox;
    const center: [number, number] = [(bbox[0] + bbox[2]) * 0.5, (bbox[1] + bbox[3]) * 0.5];
    const restoredPlace: AtlasPlace = {
      id: proj.id,
      name: proj.selection_name,
      scope: "region",
      areaKm2: 0,
      recommendedScale: proj.scale,
      bbox,
      center,
    };
    const restoredPin =
      typeof proj.spawn_lat === "number" &&
      typeof proj.spawn_lon === "number" &&
      Number.isFinite(proj.spawn_lat) &&
      Number.isFinite(proj.spawn_lon)
        ? {
            lat: proj.spawn_lat,
            lon: proj.spawn_lon,
            label: proj.spawn_label?.trim() || "My Home",
          }
        : null;
    const restoredRoutePoints =
      Array.isArray(proj.route_waypoints) && proj.route_waypoints.length >= 2
        ? proj.route_waypoints
        : null;
    const restoredRoute = restoredRoutePoints
      ? {
          fromLabel: proj.spawn_label?.trim() || "Start",
          toLabel: proj.selection_name,
          points: restoredRoutePoints,
          distanceKm: 0,
          corridorTiles: proj.tiles.length,
          estimatedTiles: proj.tiles.length,
          usedLiveOsrm: true,
        }
      : null;
    const nextMaxTiles =
      typeof proj.max_tiles === "number" && proj.max_tiles >= 1
        ? proj.max_tiles
        : Math.max(maxTiles, proj.tiles.length || 1);
    setOpenedProjectId(proj.id);
    setSelectedPlaces([restoredPlace]);
    setHomePin(restoredPin);
    setActiveRoute(restoredRoute);
    setScale(proj.scale);
    setPreset(proj.preset);
    setMaxTiles(nextMaxTiles);
    setOfflineDemo(false);
    setSourceKind("live");
    setPbfPath("");
    setBuiltProjectId(proj.id);
    setBuiltTiles(proj.tiles);
    setBuiltBuildingCount(proj.building_count ?? 0);
    setScsValidation(null);
    setLastExportedScsKey(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
    setActiveTile(proj.tiles.length > 1 ? ALL_SECTORS_TILE_ID : (proj.tiles[0] ?? "t+0000+0000"));
    setGlbVersion(Date.now());
    setLastBuildKey(
      makeBuildKey(
        proj.id,
        bbox,
        proj.scale,
        proj.preset,
        nextMaxTiles,
        false,
        "",
        restoredPin,
        restoredRoutePoints
      )
    );
    setViewMode("3d");
    setInspectorTab("export");
    reportStatus(`Opened saved project "${proj.selection_name}" (${proj.tiles.length} sector(s))`);
    const openedId = proj.id;
    const openedGame = gameTarget;
    void getProjectValidation(openedId, openedGame).then((ev) => {
      if (openedId !== proj.id) return;
      const val = parseValidationReport(ev?.data?.validation);
      if (val) setScsValidation(val);
    });
  };

  const handleDeleteProject = async (id: string) => {
    try {
      const ev = await deleteProject(id);
      setConfirmDeleteId(null);
      if (builtProjectId === id) {
        setBuiltProjectId(null);
        setBuiltTiles([]);
        setLastBuildKey(null);
        setGlbVersion(0);
      }
      if (openedProjectId === id) {
        setOpenedProjectId(null);
      }
      reportStatus(ev.message || `Deleted project ${id}`);
      await refreshProjects();
    } catch (err) {
      reportStatus(`Delete error: ${String(err)}`);
    }
  };

  const handleCancelBuild = async () => {
    const targetId = activeBuildProjectIdRef.current ?? activeBuildProjectId;
    if (!targetId) return;
    try {
      const ev = await cancelBuild(targetId);
      reportStatus(ev.message || "Cancellation requested.");
    } catch (err) {
      reportStatus(`Cancel error: ${String(err)}`);
    }
  };

  const handleBuild = async () => {
    const buildTargetId = projectId;
    activeBuildProjectIdRef.current = buildTargetId;
    setActiveBuildProjectId(buildTargetId);
    setBusy(true);
    setBusyLabel("Building Sectors...");
    setProgress({
      type: "progress",
      project_id: buildTargetId,
      stage: "init",
      pct: 4,
      message: "Starting build pipeline...",
    });
    try {
      const buildKeySnapshot = desiredBuildKey;
      const res = await buildProject(buildTargetId, {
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
        spawn_lat: homePin?.lat,
        spawn_lon: homePin?.lon,
        spawn_label: homePin?.label,
        route_waypoints: activeRoute?.points,
      });
      setBuiltProjectId(res.project_id);
      setBuiltTiles(res.tiles);
      setBuiltBuildingCount(res.building_count);
      setScsValidation(null);
      setActiveTile(
        res.tiles.length > 1 ? ALL_SECTORS_TILE_ID : (res.tiles[0] ?? "t+0000+0000")
      );
      setGlbVersion(Date.now());
      setLastBuildKey(buildKeySnapshot);
      setLastExportedScsKey(null);
      setDriveDeliveryConfirmed(false);
      setSaveReloadConfirmed(false);
      setPartialCoverageWarning(res.partial_coverage_warning ?? null);
      setAttribution(res.attribution);
      setHasNc(res.has_non_commercial);
      setViewMode("3d");
      setInspectorTab("export");
      const demTag = res.dem_resolution
        ? `${res.dem_resolution}×${res.dem_resolution} DEM`
        : "DEM";
      const layers: string[] = [];
      if (!res.used_live_osm) {
        layers.push("Offline Synthetic Demo");
      } else {
        layers.push("Live OSM");
        if (res.used_copernicus_dem) {
          layers.push("Copernicus DEM");
        } else if (res.used_live_dem) {
          layers.push("Terrarium DEM");
        } else {
          layers.push("Flat DEM Fallback");
        }
        if (res.used_worldcover) {
          layers.push("WorldCover");
        }
      }
      reportStatus(
        `Built ${res.tiles.length}/${res.total_estimated_tiles} sector(s) for ${res.selection_name} (${res.road_count} roads, ${res.building_count} buildings, ${demTag}) · ${layers.join(" + ")}`
      );
      void refreshProjects();
    } catch (err) {
      reportStatus(`Build error: ${String(err)}`);
    } finally {
      activeBuildProjectIdRef.current = null;
      setActiveBuildProjectId(null);
      setBusy(false);
      setProgress(null);
    }
  };

  const handleProbe = async () => {
    setBusy(true);
    setBusyLabel("Probing...");
    try {
      const ev = await probePlugin(selectedPlugin, gameTarget);
      setProbeInfo(ev);
      reportStatus(
        `Probe (${selectedPlugin}${selectedPlugin === "scs" ? `/${gameTarget.toUpperCase()}` : ""}): ${ev.message}`
      );
    } catch (err) {
      reportStatus(`Probe error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExport = async () => {
    setBusy(true);
    setBusyLabel("Exporting Mod...");
    const targetTile =
      activeTile === ALL_SECTORS_TILE_ID
        ? selectedPlugin === "gltf"
          ? ALL_SECTORS_TILE_ID
          : (builtTiles[0] ?? "t+0000+0000")
        : activeTile;
    try {
      const ev = await exportProject(projectId, {
        plugin_id: selectedPlugin,
        tile_id: targetTile,
        dlc_mode: dlcMode,
        perf_tier: perfTier,
        game_target: gameTarget,
        minecraft_scale: selectedPlugin === "minecraft" ? minecraftScale : undefined,
        building_budget: selectedPlugin === "scs" ? buildingBudget : undefined,
      });
      if (selectedPlugin === "scs") {
        setLastExportedScsKey(currentScsExportKey);
        setDriveDeliveryConfirmed(false);
        setSaveReloadConfirmed(false);
        const val = parseValidationReport(ev.data?.Validation);
        setScsValidation(val);
      }
      reportStatus(`Export (${selectedPlugin}): ${ev.message}`);
      void refreshProjects();
    } catch (err) {
      reportStatus(`Export error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleVerifyEts2Log = async (logKind: "game" | "editor" = "game") => {
    const reqExportKey = currentScsExportKey;
    const reqTarget = gameTarget;
    setBusy(true);
    setBusyLabel(
      `Checking ${reqTarget.toUpperCase()} ${logKind === "editor" ? "editor.log.txt" : "game.log.txt"}...`
    );
    try {
      const ev = await verifyEts2GameLog(projectId, {
        game_target: reqTarget,
        log_kind: logKind,
        drive_delivery_verified: logKind === "game" ? driveDeliveryConfirmed : false,
        save_reload_verified: logKind === "game" ? saveReloadConfirmed : false,
      });
      if (currentScsExportKeyRef.current !== reqExportKey) return;
      const val = parseValidationReport(ev.data?.Validation);
      if (val) {
        setScsValidation(val);
      } else if (ev.status !== "ok") {
        setScsValidation(null);
      }
      reportStatus(
        `${logKind === "editor" ? "Editor" : "Game"} log check (${reqTarget.toUpperCase()}): ${ev.message}`
      );
    } catch (err) {
      if (currentScsExportKeyRef.current === reqExportKey) {
        setScsValidation(null);
      }
      reportStatus(`Log check error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleAutoValidateEditor = async () => {
    const reqExportKey = currentScsExportKey;
    const reqTarget = gameTarget;
    setBusy(true);
    setBusyLabel(`Auto-validating in ${reqTarget.toUpperCase()} Editor...`);
    try {
      const ev = await validateEts2EditorOneShot(
        projectId,
        reqTarget,
        dlcMode,
        perfTier,
        buildingBudget
      );
      if (currentScsExportKeyRef.current !== reqExportKey) return;
      const val = parseValidationReport(ev.data?.Validation);
      if (val) {
        setScsValidation(val);
      } else if (ev.status !== "ok") {
        setScsValidation(null);
      }
      reportStatus(
        `One-Click ${reqTarget.toUpperCase()} Editor Check: ${ev.message}`
      );
    } catch (err) {
      if (currentScsExportKeyRef.current === reqExportKey) {
        setScsValidation(null);
      }
      reportStatus(`Auto-Validate error: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleExportHaulpack = async () => {
    setBusy(true);
    setBusyLabel("Exporting HaulPack...");
    try {
      const ev = await exportHaulpackManifest(projectId, gameTarget);
      const manifestJson =
        typeof ev.data?.json === "string" ? ev.data.json : undefined;
      const manifestPath =
        typeof ev.data?.path === "string" ? ev.data.path : undefined;
      let copied = false;
      if (manifestJson && navigator.clipboard?.writeText) {
        try {
          await navigator.clipboard.writeText(manifestJson);
          copied = true;
        } catch {
          // Clipboard permission may be unavailable in embedded WebView
        }
      }
      reportStatus(
        `HaulPack manifest exported${manifestPath ? ` → ${manifestPath}` : ""}${
          copied ? " (JSON copied to clipboard)" : ""
        }`
      );
    } catch (err) {
      reportStatus(`HaulPack export error: ${String(err)}`);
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
        reportStatus(
          `Geofabrik ${selectedPlace.countryCode} ready (${(r.bytes / 1048576).toFixed(1)} MB)`
        );
      })
      .catch((err) => reportStatus(`PBF download error: ${String(err)}`))
      .finally(() => setBusy(false));
  };

  const handleCopyLog = async () => {
    const text = activityLog.map((e) => `[${e.ts}] ${e.message}`).join("\n");
    if (navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(text);
        setStatusLine("Activity log copied to clipboard.");
      } catch {
        setStatusLine("Clipboard unavailable.");
      }
    }
  };

  const sessionToken = getSessionToken();
  const tokenQs = sessionToken ? `&token=${encodeURIComponent(sessionToken)}` : "";
  const glbUrl =
    glbVersion > 0 && builtProjectId
      ? activeTile === ALL_SECTORS_TILE_ID && builtTiles.length > 1
        ? `/api/projects/${encodeURIComponent(builtProjectId)}/preview-world.glb?t=${glbVersion}${tokenQs}`
        : `/api/projects/${encodeURIComponent(builtProjectId)}/tiles/${encodeURIComponent(
            activeTile === ALL_SECTORS_TILE_ID ? (builtTiles[0] ?? "t+0000+0000") : activeTile
          )}/preview.glb?t=${glbVersion}${tokenQs}`
      : null;

  const toggleAllHuds = () => {
    const next = !(leftHudOpen && rightHudOpen);
    setLeftHudOpen(next);
    setRightHudOpen(next);
  };

  const progressPct =
    progress?.pct ??
    (progress?.current !== undefined && progress?.total
      ? Math.min(100, Math.round((progress.current / progress.total) * 100))
      : null);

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
            <span className="brand-tag">v0.11.0</span>
          </div>
        </div>

        <button
          type="button"
          className="breadcrumb-pill"
          onClick={() => {
            setLeftHudOpen(true);
            setLeftTab("atlas");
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
            routePoints={activeRoute?.points ?? null}
            theme={theme}
            leftHudOpen={leftHudOpen}
            rightHudOpen={rightHudOpen}
            onMapClick={handleMapClick}
            onDrawBbox={handleDrawBbox}
          />
        ) : (
          <Suspense
            fallback={
              <div className="viewport-overlay">
                <div className="viewport-card">
                  <div className="viewport-card-icon">
                    <SpinnerGap size={22} className="spin" />
                  </div>
                  <h3>Loading 3D Engine</h3>
                  <p>Initializing Three.js viewport chunk...</p>
                </div>
              </div>
            }
          >
            <Viewport3D
              glbUrl={glbUrl}
              projectId={builtProjectId}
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
          </Suspense>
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
            <span className="hud-title">
              {leftTab === "atlas" ? "World Atlas" : "Saved Projects"}
            </span>
            <span className="hud-count">
              {leftTab === "atlas" ? visiblePlaces.length : savedProjects.length}
            </span>
          </div>
          <div style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            {leftTab === "projects" && (
              <button
                type="button"
                className="hud-close-btn"
                onClick={() => void refreshProjects()}
                title="Refresh saved projects"
                aria-label="Refresh saved projects"
              >
                <ArrowsClockwise size={13} className={loadingProjects ? "spin" : ""} />
              </button>
            )}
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
        </div>

        <div className="hud-scroll">
          <div className="segmented-track cols-2" role="tablist" aria-label="Explorer section">
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === "atlas"}
              className={`segmented-btn ${leftTab === "atlas" ? "active" : ""}`}
              onClick={() => setLeftTab("atlas")}
            >
              Atlas
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={leftTab === "projects"}
              className={`segmented-btn ${leftTab === "projects" ? "active" : ""}`}
              onClick={() => {
                setLeftTab("projects");
                void refreshProjects();
              }}
            >
              Projects ({savedProjects.length})
            </button>
          </div>

          {leftTab === "atlas" ? (
            <>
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
                    No matching locations found. Try another city, region, or click/draw directly on the 2D map.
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
            </>
          ) : (
            <div className="place-list">
              {savedProjects.length === 0 ? (
                <div className="empty-hint">
                  No saved builds on disk yet. Select a region in Atlas and click Build World.
                </div>
              ) : (
                savedProjects.map((proj) => {
                  const isOpen = builtProjectId === proj.id;
                  const confirming = confirmDeleteId === proj.id;
                  return (
                    <div
                      key={proj.id}
                      className={`project-card ${isOpen ? "active" : ""}`}
                    >
                      <div className="project-card-head">
                        <span className="place-name">{proj.selection_name}</span>
                        <span className="scale-badge">{formatScale(proj.scale)}</span>
                      </div>
                      <div className="project-card-meta mono">
                        <span>{proj.tiles.length} sector{proj.tiles.length === 1 ? "" : "s"}</span>
                        <span>·</span>
                        <span>{formatBytes(proj.disk_bytes)}</span>
                        <span>·</span>
                        <span>{proj.preset}</span>
                      </div>
                      {proj.exported_files.length > 0 && (
                        <div className="project-card-badges">
                          {proj.exported_files.slice(0, 4).map((f) => (
                            <span key={f} className="project-badge">
                              {f}
                            </span>
                          ))}
                          {proj.exported_files.length > 4 && (
                            <span className="project-badge">
                              +{proj.exported_files.length - 4}
                            </span>
                          )}
                        </div>
                      )}
                      <div className="project-card-actions">
                        <button
                          type="button"
                          className="btn compact"
                          onClick={() => handleOpenProject(proj)}
                        >
                          <Cube size={13} />
                          Open
                        </button>
                        {confirming ? (
                          <div style={{ display: "inline-flex", gap: 4 }}>
                            <button
                              type="button"
                              className="btn danger compact"
                              onClick={() => void handleDeleteProject(proj.id)}
                            >
                              Confirm
                            </button>
                            <button
                              type="button"
                              className="btn secondary compact"
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              Cancel
                            </button>
                          </div>
                        ) : (
                          <button
                            type="button"
                            className="btn secondary compact"
                            onClick={() => setConfirmDeleteId(proj.id)}
                            title={`Delete ${proj.selection_name}`}
                            aria-label={`Delete ${proj.selection_name}`}
                          >
                            <Trash size={13} />
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          )}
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

              <div className="field-group">
                <div className="field-head">
                  <span>Spawn Outside My Home</span>
                  <span className="field-hint">
                    {homePin ? "Pinned" : "Optional"}
                  </span>
                </div>
                <div className="pbf-row">
                  <input
                    type="text"
                    className="text-input"
                    aria-label="Home address or lat, lon"
                    placeholder="Street address or lat, lon (e.g. 1.3048, 103.8318)"
                    value={homeQuery}
                    onChange={(e) => setHomeQuery(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handlePinHomeAddress();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn secondary compact"
                    disabled={busy || homeSearching || homeQuery.trim().length === 0}
                    onClick={() => void handlePinHomeAddress()}
                    title="Geocode address or coordinates and pin truck spawn outside your home"
                  >
                    {homeSearching ? (
                      <SpinnerGap size={13} className="spin" />
                    ) : (
                      <MapPin size={13} />
                    )}
                    Pin
                  </button>
                </div>
                {homePin ? (
                  <div className="banner ok">
                    <House size={15} weight="fill" />
                    <span>
                      <strong>{homePin.label}</strong>{" "}
                      <span className="mono">
                        ({homePin.lat.toFixed(4)}, {homePin.lon.toFixed(4)})
                      </span>
                    </span>
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => {
                        cancelPendingHomeSearch();
                        setHomePin(null);
                        setScsValidation(null);
                        setLastExportedScsKey(null);
                      }}
                      aria-label="Clear home spawn pin"
                    >
                      Clear
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="btn secondary compact"
                    disabled={busy}
                    onClick={() =>
                      applyHomePin(
                        selectedPlace.center[0],
                        selectedPlace.center[1],
                        `${selectedPlace.name} Center`
                      )
                    }
                  >
                    <House size={13} />
                    Pin Current Map Center as Home Spawn
                  </button>
                )}
              </div>

              <div className="field-group">
                <div className="field-head">
                  <span>Point-to-Point Route Drive</span>
                  <span className="field-hint">
                    {activeRoute
                      ? `${activeRoute.corridorTiles} sectors`
                      : "Corridor"}
                  </span>
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <input
                    type="text"
                    className="text-input"
                    aria-label="Route start address or lat, lon"
                    placeholder="From (e.g. Times Square, NY or lat, lon)"
                    value={routeFromQuery}
                    onChange={(e) => setRouteFromQuery(e.target.value)}
                  />
                  <div className="pbf-row">
                    <input
                      type="text"
                      className="text-input"
                      aria-label="Route destination address or lat, lon"
                      placeholder="To (e.g. Brooklyn Bridge, NY or lat, lon)"
                      value={routeToQuery}
                      onChange={(e) => setRouteToQuery(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void handlePlanRoute();
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="btn secondary compact"
                      disabled={
                        busy ||
                        routePlanning ||
                        routeFromQuery.trim().length === 0 ||
                        routeToQuery.trim().length === 0
                      }
                      onClick={() => void handlePlanRoute()}
                      aria-label="Plan Route"
                    >
                      {routePlanning ? (
                        <SpinnerGap size={13} className="spin" />
                      ) : (
                        <PathIcon size={13} />
                      )}
                      Route
                    </button>
                  </div>
                </div>
                {activeRoute && (
                  <div className="banner ok">
                    <PathIcon size={15} weight="bold" />
                    <span>
                      <strong>{activeRoute.distanceKm.toFixed(1)} km</strong> ·{" "}
                      {activeRoute.corridorTiles}/{activeRoute.estimatedTiles}{" "}
                      corridor sectors
                    </span>
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => {
                        cancelPendingRoutePlan();
                        setActiveRoute(null);
                        setScsValidation(null);
                        setLastExportedScsKey(null);
                      }}
                      aria-label="Clear route corridor"
                    >
                      Clear
                    </button>
                  </div>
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

              {selectedPlugin === "minecraft" && (
                <div className="field-group">
                  <div className="field-head">
                    <span>Minecraft Scale</span>
                    <span className="field-hint">1:{minecraftScale} m/block</span>
                  </div>
                  <div className="segmented-track cols-4">
                    {MINECRAFT_SCALES.map((s) => (
                      <button
                        key={s}
                        type="button"
                        aria-pressed={minecraftScale === s}
                        className={`segmented-btn ${minecraftScale === s ? "active-accent" : ""}`}
                        onClick={() => setMinecraftScale(s)}
                      >
                        1:{s}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {selectedPlugin === "scs" && (
                <>
                  <div className="field-group">
                    <div className="field-head">
                      <span>Truck Simulator Target</span>
                    </div>
                    <div className="segmented-track cols-2">
                      <button
                        type="button"
                        disabled={busy}
                        aria-pressed={gameTarget === "ets2"}
                        className={`segmented-btn ${gameTarget === "ets2" ? "active-accent" : ""}`}
                        onClick={() => {
                          setGameTarget("ets2");
                          setScsValidation(null);
                          setDriveDeliveryConfirmed(false);
                          setSaveReloadConfirmed(false);
                        }}
                      >
                        ETS2 (Europe)
                      </button>
                      <button
                        type="button"
                        disabled={busy}
                        aria-pressed={gameTarget === "ats"}
                        className={`segmented-btn ${gameTarget === "ats" ? "active-accent" : ""}`}
                        onClick={() => {
                          setGameTarget("ats");
                          setScsValidation(null);
                          setDriveDeliveryConfirmed(false);
                          setSaveReloadConfirmed(false);
                        }}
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
                        onClick={() => {
                          setPerfTier("ultra-light");
                          setBuildingBudget(defaultBuildingBudgetForTier("ultra-light"));
                        }}
                      >
                        Ultra-Light
                      </button>
                      <button
                        type="button"
                        aria-pressed={perfTier === "balanced"}
                        className={`segmented-btn ${perfTier === "balanced" ? "active" : ""}`}
                        onClick={() => {
                          setPerfTier("balanced");
                          setBuildingBudget(defaultBuildingBudgetForTier("balanced"));
                        }}
                      >
                        Balanced
                      </button>
                      <button
                        type="button"
                        aria-pressed={perfTier === "high"}
                        className={`segmented-btn ${perfTier === "high" ? "active" : ""}`}
                        onClick={() => {
                          setPerfTier("high");
                          setBuildingBudget(defaultBuildingBudgetForTier("high"));
                        }}
                      >
                        High
                      </button>
                    </div>
                  </div>

                  <div className="field-group">
                    <div className="field-head">
                      <span>Building Density Budget</span>
                      <span className="field-hint mono">
                        {buildingBudget.toLocaleString()} / tile
                      </span>
                    </div>
                    <div className="segmented-track cols-4">
                      {BUILDING_BUDGET_PRESETS.map((opt) => (
                        <button
                          key={opt.value}
                          type="button"
                          aria-pressed={buildingBudget === opt.value}
                          className={`segmented-btn ${buildingBudget === opt.value ? "active-accent" : ""}`}
                          onClick={() => setBuildingBudget(opt.value)}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                    <div className="density-preview-card">
                      <div className="density-slider-row">
                        <input
                          type="range"
                          min={200}
                          max={6000}
                          step={100}
                          aria-label="Building density budget per tile"
                          value={Math.min(6000, Math.max(200, buildingBudget))}
                          onChange={(e) => setBuildingBudget(Number(e.target.value))}
                        />
                      </div>
                      <div className="density-preview-meta">
                        <span>Pre-Export Retention</span>
                        <span className="mono">
                          {builtBuildingCount > 0
                            ? `${buildingRetention.plannedCount.toLocaleString()} / ${builtBuildingCount.toLocaleString()} (${buildingRetention.retentionPct.toFixed(1)}%)`
                            : `Up to ${buildingRetention.totalBudget.toLocaleString()} buildings`}
                        </span>
                      </div>
                      <div className="coverage-track">
                        <div
                          className={`coverage-fill ${buildingRetention.capped ? "partial" : ""}`}
                          style={{
                            width: `${Math.max(4, Math.min(100, buildingRetention.retentionPct))}%`,
                          }}
                        />
                      </div>
                      <span className="density-preview-note">
                        Prioritizes landmarks, roadside facades along exported streets, and urban centers before applying the per-tile budget.
                      </span>
                    </div>
                  </div>

                  {scsValidation && (
                    <section className="validation-ladder-card" aria-label="Validation and playability status">
                      <div className="validation-head">
                        <span className="validation-title">Validation Ladder</span>
                        <span
                          className={`cert-pill ${formatCertificationLabel(scsValidation.certification_status).cls}`}
                        >
                          {formatCertificationLabel(scsValidation.certification_status).text}
                        </span>
                      </div>
                      {summarizeValidationMetrics(scsValidation.metrics).length > 0 && (
                        <div className="validation-metrics-grid">
                          {summarizeValidationMetrics(scsValidation.metrics).map((m) => (
                            <div key={m.label} className={`metric-chip ${m.tone}`}>
                              <span className="metric-chip-label">{m.label}</span>
                              <span className="metric-chip-value mono">{m.value}</span>
                            </div>
                          ))}
                        </div>
                      )}
                      <div className="validation-levels">
                        {scsValidation.levels.map((lvl) => (
                          <div key={lvl.id} className="validation-row">
                            <div className="validation-row-top">
                              <span>{lvl.label}</span>
                              <span className={`validation-status ${lvl.status}`}>
                                {lvl.status}
                              </span>
                            </div>
                            <span className="validation-detail">{lvl.detail}</span>
                          </div>
                        ))}
                      </div>
                      <div className="validation-attest-row">
                        <label className="attest-checkbox">
                          <input
                            type="checkbox"
                            checked={driveDeliveryConfirmed}
                            onChange={(e) => setDriveDeliveryConfirmed(e.target.checked)}
                          />
                          <span>Verified live drive &amp; cargo delivery</span>
                        </label>
                        <label className="attest-checkbox">
                          <input
                            type="checkbox"
                            checked={saveReloadConfirmed}
                            onChange={(e) => setSaveReloadConfirmed(e.target.checked)}
                          />
                          <span>Verified save &amp; reload (0 resets)</span>
                        </label>
                      </div>
                      <button
                        type="button"
                        className="btn compact"
                        onClick={() => void handleAutoValidateEditor()}
                        disabled={busy || !hasExportedCurrentGame}
                        title={`Runs ${gameTarget.toUpperCase()} Map Editor headlessly in an isolated temporary profile and certifies zero mod errors`}
                      >
                        <ShieldCheck size={14} weight="bold" />
                        Auto-Validate in {gameTarget.toUpperCase()} Editor
                      </button>
                      <div className="btn-row-2">
                        <button
                          type="button"
                          className="btn secondary compact"
                          onClick={() => void handleVerifyEts2Log("editor")}
                          disabled={busy}
                        >
                          Check editor.log.txt
                        </button>
                        <button
                          type="button"
                          className="btn secondary compact"
                          onClick={() => void handleVerifyEts2Log("game")}
                          disabled={busy}
                        >
                          Check game.log.txt
                        </button>
                      </div>
                      <div className="play-guide-box">
                        <span className="play-guide-title">How to play in {gameTarget.toUpperCase()}</span>
                        <span className="play-guide-steps">
                          1. Click <strong>Copy to {gameTarget.toUpperCase()}</strong> → launch game.<br />
                          2. Create a local career (disable Steam Cloud) → enable mod in <strong>Mods</strong> → set <strong>Map module</strong> to <code className="mono">{projectId}.mbd</code>.
                        </span>
                      </div>
                    </section>
                  )}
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
          {busy && (
            <div className="progress-box">
              <div className="progress-head">
                <span className="progress-stage">
                  {progress?.stage ?? busyLabel}
                </span>
                <span className="mono">
                  {progressPct !== null ? `${progressPct}%` : "…"}
                </span>
              </div>
              <div className="progress-track">
                <div
                  className={`progress-fill ${progressPct === null ? "indeterminate" : ""}`}
                  style={{ width: progressPct !== null ? `${progressPct}%` : "35%" }}
                />
              </div>
            </div>
          )}

          {inspectorTab === "build" ? (
            busy ? (
              activeBuildProjectId !== null ? (
                <div className="btn-row-2">
                  <button type="button" className="btn" disabled>
                    <SpinnerGap size={15} className="spin" />
                    {busyLabel}
                  </button>
                  <button
                    type="button"
                    className="btn danger"
                    onClick={() => void handleCancelBuild()}
                  >
                    <Stop size={14} weight="fill" />
                    Cancel
                  </button>
                </div>
              ) : (
                <button type="button" className="btn" disabled>
                  <SpinnerGap size={15} className="spin" />
                  {busyLabel}
                </button>
              )
            ) : (
              <button
                type="button"
                className="btn"
                onClick={handleBuild}
                disabled={missingPbfPath}
                title={missingPbfPath ? "Select a local .osm.pbf file first" : undefined}
              >
                <Hammer size={15} weight="bold" />
                {hasFreshBuild ? "Rebuild World" : "Build World"}
              </button>
            )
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
                      .then((ev) => reportStatus(ev.message))
                      .catch((err) => reportStatus(`Open folder error: ${String(err)}`))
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
                    installEts2Mod(projectId, gameTarget, dlcMode, perfTier, buildingBudget)
                      .then((ev) => reportStatus(ev.message))
                      .catch((err) => reportStatus(`Install error: ${String(err)}`))
                  }
                  disabled={busy || selectedPlugin !== "scs" || !hasExportedCurrentGame}
                  title={
                    hasExportedCurrentGame
                      ? `Install verified ${gameTarget.toUpperCase()} archive`
                      : `Export for ${gameTarget.toUpperCase()} (${dlcMode}/${perfTier}/${buildingBudget}) first`
                  }
                >
                  Copy to {gameTarget.toUpperCase()}
                </button>
              </div>

              {selectedPlugin === "scs" && hasExportedCurrentGame && (
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() => {
                    if (busy) return;
                    setBusy(true);
                    setBusyLabel(`Setting up ${gameTarget.toUpperCase()} profile...`);
                    void createEts2Profile(
                      projectId,
                      gameTarget,
                      dlcMode,
                      perfTier,
                      buildingBudget
                    )
                      .then((ev) => reportStatus(ev.message))
                      .catch((err) =>
                        reportStatus(`Profile setup error: ${String(err)}`)
                      )
                      .finally(() => setBusy(false));
                  }}
                  disabled={busy}
                  title={`Installs/updates the verified ${gameTarget.toUpperCase()} .scs mod and creates a new non-Steam-Cloud career profile for ${projectId}.mbd (never overwrites existing careers)`}
                >
                  <House size={14} />
                  1-Click {gameTarget.toUpperCase()} Career Profile
                </button>
              )}

              {selectedPlugin === "scs" && hasExportedCurrentGame && (
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() => void handleExportHaulpack()}
                  disabled={busy}
                >
                  <Export size={14} />
                  Export for HaulPack (.haulpack.json)
                </button>
              )}

              {selectedPlugin === "scs" && (
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() =>
                    launchEts2Editor(projectId, gameTarget, dlcMode, perfTier, buildingBudget)
                      .then((ev) => reportStatus(ev.message))
                      .catch((err) =>
                        reportStatus(`Launch ${gameTarget.toUpperCase()} error: ${String(err)}`)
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

      {logOpen && (
        <section className="log-drawer" aria-label="Activity Log">
          <div className="log-drawer-header">
            <div className="hud-title-group">
              <ListBullets size={14} style={{ color: "var(--accent)" }} />
              <span className="hud-title">Activity Log</span>
              <span className="hud-count">{activityLog.length}</span>
            </div>
            <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <button
                type="button"
                className="btn secondary compact"
                onClick={() => void handleCopyLog()}
              >
                <Copy size={12} />
                Copy Log
              </button>
              <button
                type="button"
                className="btn secondary compact"
                onClick={() => setActivityLog([])}
              >
                Clear
              </button>
              <button
                type="button"
                className="hud-close-btn"
                onClick={() => setLogOpen(false)}
                aria-label="Close Activity Log"
              >
                <X size={13} />
              </button>
            </div>
          </div>
          <div className="log-drawer-body mono">
            {activityLog.length === 0 ? (
              <div className="log-empty">No activity logged yet.</div>
            ) : (
              activityLog
                .slice()
                .reverse()
                .map((entry, idx) => (
                  <div key={`${entry.ts}-${idx}`} className="log-entry">
                    <span className="log-ts">{entry.ts}</span>
                    <span className="log-msg">{entry.message}</span>
                  </div>
                ))
            )}
          </div>
        </section>
      )}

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
        <button
          type="button"
          className="status-log-btn"
          onClick={() => setLogOpen((o) => !o)}
          title="Toggle Activity Log drawer"
        >
          {busy && <SpinnerGap size={12} className="spin" style={{ color: "var(--accent)" }} />}
          <span className="status-feed-text" role="status" aria-live="polite">
            {statusLine}
          </span>
          <span className="hud-count">{activityLog.length}</span>
        </button>
      </footer>
    </div>
  );
}
