import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowSquareOut,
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
  AppUpdateInfo,
  Atlas19CatalogItem,
  Atlas19StatusResponse,
  AtlasPlanSectorsResponse,
  AttributionEntry,
  CachedPbfEntry,
  DataPreset,
  PbfCatalogEntry,
  PbfDeltaCheckResult,
  PluginEvent,
  PluginManifest,
  ProgressFrame,
  ProjectSummary,
  ScaleMode,
  AppSettingsResponse,
  UpdateAppSettingsRequest,
  ValidationReport,
  applyPbfDelta,
  buildProject,
  cancelBuild,
  cancelGeofabrikDownload,
  cancelPbfDelta,
  checkAppUpdate,
  checkPbfDelta,
  createEts2Profile,
  deletePbfDelta,
  deleteProject,
  discardGeofabrikPartial,
  downloadGeofabrikPbf,
  exportAtlas19Part,
  exportHaulpackManifest,
  exportProject,
  fetchAtlasBoundary,
  getAppSettings,
  getAtlas19Status,
  getGeofabrikCatalog,
  getJobWsUrl,
  getProjectBoundary,
  getProjectValidation,
  getSessionToken,
  getSupportedGeofabrikCountries,
  installAppUpdate,
  installAtlas19Ets2,
  installEts2Mod,
  launchEts2Editor,
  listPlugins,
  listProjects,
  openExportFolder,
  pickPbfFile,
  planAtlasRoute,
  planAtlasSectors,
  probePlugin,
  rebuildAtlas19Core,
  removeAtlas19Part,
  searchAtlas,
  toggleAtlas19Part,
  updateAppSettings,
  validateAtlas19Editor,
  validateEts2EditorOneShot,
  verifyAtlas19Combo,
  verifyEts2GameLog,
} from "./api";
import GlobalAtlas19Panel, {
  type Atlas19BatchState,
} from "./components/GlobalAtlas19Panel";
import {
  ATLAS_PLACES,
  AtlasPlace,
  AtlasScope,
  computeSectorGrid,
  mergePlaceBboxes,
  scaleDivisor,
} from "./data/atlas";
import {
  MAX_LIVE_OVERPASS_SECTORS,
  MAX_SECTOR_BUDGET,
  type PolygonSectorFeature,
  boundaryFingerprint,
  computePolygonSectorPlan,
  getCountryBoundary,
  getCountryBoundaryById,
  parseBoundaryPolygons,
  pointInParsedPolygons,
} from "./data/worldBoundaries";
import MapPicker from "./components/MapPicker";
import {
  atlas19BatchProjectId,
  checkCuratedPbfCoverageWarning,
  computeAtlas19BatchTileBudget,
  computeCatalogRegionFocusTransition,
  computeDataSourceChangeTransition,
  computePbfGenerationKey,
  reconcileDeltaCheckWithCachedPbfs,
  shouldAcceptDeltaCheckCompletion,
  defaultBuildingBudgetForTier,
  estimateBuildingRetention,
  estimateWorldOutputSizes,
  evaluateAtlas19BatchCompletion,
  extractPluginValidation,
  formatAtlas19BatchCompletionMessage,
  formatByteRange,
  formatBytes,
  formatCertificationLabel,
  formatCustomPlaceName,
  formatEta,
  formatEtaClock,
  formatReplicationCadence,
  formatScale,
  formatTransferSpeed,
  formatUnixDateShort,
  isSameLocalPath,
  makeBuildKey,
  nextProgressLogDecision,
  parseValidationReport,
  parseWsMessage,
  progressFrameMatchesActive,
  projectAtlas19PanelView,
  reconcileCuratedProjectIdentity,
  resolveAtlas19QuickIntent,
  resolveDeltaStatusBadge,
  resolvePreferredPbfExtract,
  resolveStartupPbfHydration,
  scaleAwareClickBbox,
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

const PRESET_OPTIONS: { id: DataPreset; label: string; spec: string }[] = [
  { id: "Fast", label: "Fast", spec: "64 DEM" },
  { id: "Balanced", label: "Balanced", spec: "96 DEM" },
  { id: "Ultra", label: "Ultra", spec: "128 DEM" },
];

const MINECRAFT_SCALES = [1, 2, 4, 8] as const;
const SECTOR_BUDGETS = [1, 4, 9, 16, 36, 64, 256] as const;
const BUILDING_BUDGET_PRESETS = [
  { value: 600, label: "600" },
  { value: 1800, label: "1.8k" },
  { value: 3500, label: "3.5k" },
  { value: 6000, label: "6k" },
] as const;

type DataSourceKind = "live" | "pbf" | "demo";
type InspectorTab = "build" | "export";
type LeftHudTab = "atlas" | "global19" | "projects";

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
  const [dynamicBoundaries, setDynamicBoundaries] = useState<Record<string, unknown>>({});
  const [clipToBoundary, setClipToBoundary] = useState(true);
  const [fullCoverageMode, setFullCoverageMode] = useState(false);

  const [savedProjects, setSavedProjects] = useState<ProjectSummary[]>([]);
  const [loadingProjects, setLoadingProjects] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [openedProjectId, setOpenedProjectId] = useState<string | null>(null);
  // P5-P2-01: Retained across source-only transitions (`live`/`pbf`/`demo`) so delayed Atlas
  // status still reconciles curated coverage warnings; cleared on actual geographic selection change.
  const [curatedLookupProjectId, setCuratedLookupProjectId] = useState<string | null>(null);

  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const hydratedSelectedPlaces = useMemo(
    () =>
      selectedPlaces.map((p) =>
        dynamicBoundaries[p.id] ? { ...p, geojson: dynamicBoundaries[p.id] } : p
      ),
    [selectedPlaces, dynamicBoundaries]
  );

  const mergedSelection = useMemo(
    () => mergePlaceBboxes(hydratedSelectedPlaces),
    [hydratedSelectedPlaces]
  );
  const selectedPlace = useMemo<AtlasPlace>(
    () => ({
      id: hydratedSelectedPlaces.map((p) => p.id).join("_") || "zurich",
      name: mergedSelection.name,
      scope:
        hydratedSelectedPlaces.length > 1
          ? "region"
          : (hydratedSelectedPlaces[0]?.scope ?? "city"),
      countryCode:
        mergedSelection.countryCodes.length === 1
          ? mergedSelection.countryCodes[0]
          : undefined,
      areaKm2: hydratedSelectedPlaces.reduce((acc, p) => acc + p.areaKm2, 0),
      recommendedScale: "OneToNineteen",
      bbox: mergedSelection.bbox,
      center: mergedSelection.center,
      // Always use mergedSelection.geojson so unresolved places in mixed multi-selections are preserved via fallback rectangles (P1-05)
      geojson: mergedSelection.geojson,
    }),
    [hydratedSelectedPlaces, mergedSelection]
  );

  const [scale, setScale] = useState<ScaleMode>("OneToNineteen");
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
  const [pbfCatalog, setPbfCatalog] = useState<PbfCatalogEntry[]>([]);
  const [savedPbfEntries, setSavedPbfEntries] = useState<CachedPbfEntry[]>([]);
  const savedPbfEntriesRef = useRef<CachedPbfEntry[]>([]);
  const [savedPbfMissing, setSavedPbfMissing] = useState(false);
  const [caseInsensitivePaths, setCaseInsensitivePaths] = useState(true);
  const caseInsensitivePathsRef = useRef(true);
  caseInsensitivePathsRef.current = caseInsensitivePaths;
  const dirtySettingsFieldsRef = useRef<Set<string>>(new Set());
  const settingsRevisionRef = useRef<number | null>(null);
  const settingsEpochRef = useRef(0);
  const settingsOpSeqRef = useRef(0);
  const minAuthoritativeSettingsOpSeqRef = useRef(0);
  const startupPreferencesHydratedRef = useRef(false);
  const settingsQueueRef = useRef<Promise<void>>(Promise.resolve());
  const [deltaCheckResult, setDeltaCheckResult] = useState<PbfDeltaCheckResult | null>(null);
  const [checkingDelta, setCheckingDelta] = useState(false);
  const deltaCheckSeqRef = useRef(0);
  const deltaCheckAbortRef = useRef<AbortController | null>(null);
  const [applyingDelta, setApplyingDelta] = useState(false);
  const activeDeltaOpRef = useRef<{ opId: string; path: string; filename: string } | null>(null);
  const pbfDeltaAbortRef = useRef<AbortController | null>(null);
  const pbfDeltaCancelTimerRef = useRef<number | null>(null);
  const [downloadingPbfKey, setDownloadingPbfKey] = useState<string | null>(null);
  const downloadingPbfKeyRef = useRef<string | null>(null);
  const [confirmLargePbfKey, setConfirmLargePbfKey] = useState<string | null>(null);
  const [pbfStreams, setPbfStreams] = useState<number>(0);
  const pbfDownloadAbortRef = useRef<AbortController | null>(null);
  const pbfCancelFallbackTimerRef = useRef<number | null>(null);
  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);
  const [updatePanelOpen, setUpdatePanelOpen] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updatingApp, setUpdatingApp] = useState(false);
  const updatingAppRef = useRef(false);
  const lastLoggedProgressKeyRef = useRef<string | null>(null);
  const lastLoggedCompletedKeyRef = useRef<string | null>(null);
  const [plugins, setPlugins] = useState<PluginManifest[]>([]);
  const [selectedPlugin, setSelectedPlugin] = useState("gltf");
  const [dlcMode, setDlcMode] = useState("base");
  const [includeSatelliteAerial, setIncludeSatelliteAerial] = useState(false);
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
    { ts: formatNow(), message: "WorldForge Studio v0.18.0 ready." },
  ]);
  const [atlas19Status, setAtlas19Status] = useState<Atlas19StatusResponse | null>(null);
  const [loadingAtlas19, setLoadingAtlas19] = useState(false);
  const [atlas19Validation, setAtlas19Validation] = useState<ValidationReport | null>(null);
  const [atlas19Message, setAtlas19Message] = useState<string | null>(null);
  const [atlas19Outcome, setAtlas19Outcome] = useState<"ok" | "error" | null>(null);
  const [atlas19ContinentFilterByGame, setAtlas19ContinentFilterByGame] = useState<
    Record<"ets2" | "ats", string>
  >({ ets2: "All", ats: "All" });
  const [atlas19SelectedByGame, setAtlas19SelectedByGame] = useState<
    Record<"ets2" | "ats", string[]>
  >({ ets2: [], ats: [] });
  const [atlas19AutoInstallByGame, setAtlas19AutoInstallByGame] = useState<
    Record<"ets2" | "ats", boolean>
  >({ ets2: true, ats: true });
  const [atlas19PulseNonce, setAtlas19PulseNonce] = useState<number>(0);
  const [atlas19ConsumedPulseNonce, setAtlas19ConsumedPulseNonce] = useState<number>(0);
  const [atlas19Batch, setAtlas19Batch] = useState<Atlas19BatchState | null>(null);
  const atlas19BatchRunningRef = useRef(false);
  const atlas19StopAfterRef = useRef(false);
  const atlas19CancelNowRef = useRef(false);
  const atlas19BannerIntentSeqRef = useRef(0);
  const gameTargetRef = useRef<"ets2" | "ats">(gameTarget);
  gameTargetRef.current = gameTarget;
  const [activeCatalogSlug, setActiveCatalogSlug] = useState<string | null>(null);
  const [activeCatalogPbfKey, setActiveCatalogPbfKey] = useState<string | null>(null);
  const [activeCatalogName, setActiveCatalogName] = useState<string | null>(null);
  const atlas19AbortRef = useRef<AbortController | null>(null);
  const atlas19SeqRef = useRef(0);

  const reportStatus = useCallback((message: string) => {
    setStatusLine(message);
    setActivityLog((prev) => {
      const next = [...prev, { ts: formatNow(), message }];
      return next.length > LOG_RING_LIMIT ? next.slice(next.length - LOG_RING_LIMIT) : next;
    });
  }, []);

  const refreshAtlas19 = useCallback(
    async (
      targetGame: "ets2" | "ats" = gameTarget
    ): Promise<{ status: Atlas19StatusResponse | null; superseded: boolean }> => {
      atlas19AbortRef.current?.abort();
      const ctrl = new AbortController();
      atlas19AbortRef.current = ctrl;
      const seq = ++atlas19SeqRef.current;
      setLoadingAtlas19(true);
      try {
        const res = await getAtlas19Status(targetGame, ctrl.signal);
        if (seq !== atlas19SeqRef.current || ctrl.signal.aborted) {
          return { status: null, superseded: true };
        }
        setAtlas19Status(res);
        return { status: res, superseded: false };
      } catch {
        const superseded = seq !== atlas19SeqRef.current || ctrl.signal.aborted;
        // NEW-P2-01: Never leave stale previous-game status visible after a non-aborted fetch error!
        if (!superseded) {
          setAtlas19Status(null);
        }
        return { status: null, superseded };
      } finally {
        if (seq === atlas19SeqRef.current) {
          atlas19AbortRef.current = null;
          setLoadingAtlas19(false);
        }
      }
    },
    [gameTarget]
  );

  useEffect(() => {
    // P2-05 & NEW-P2-01: Immediately clear stale cross-game status/messages/validation on target switch
    setAtlas19Status(null);
    setAtlas19Validation(null);
    setAtlas19Message(null);
    setAtlas19Outcome(null);
    void refreshAtlas19(gameTarget);
    return () => {
      atlas19AbortRef.current?.abort();
    };
  }, [gameTarget, refreshAtlas19]);

  // P4-P2-01 & P5-P2-01: Reconcile curated catalog identity whenever game-scoped Atlas status arrives
  // for an opened or source-switched curated project, preserving retained identity across refresh failures!
  useEffect(() => {
    if (!atlas19Status || atlas19Status.game_target !== gameTarget) return;
    if (!openedProjectId && !curatedLookupProjectId && !activeCatalogSlug) return;
    const reconciled = reconcileCuratedProjectIdentity({
      openedProjectId,
      curatedLookupProjectId,
      fallbackProjectId: curatedLookupProjectId ? slugify(selectedPlace.name, selectedPlace.bbox) : null,
      gameTarget,
      atlas19Status,
      currentSlug: activeCatalogSlug,
      currentPbfKey: activeCatalogPbfKey,
      currentName: activeCatalogName,
    });
    if (reconciled.slug !== activeCatalogSlug) setActiveCatalogSlug(reconciled.slug);
    if (reconciled.pbfKey !== activeCatalogPbfKey) setActiveCatalogPbfKey(reconciled.pbfKey);
    if (reconciled.name !== activeCatalogName) setActiveCatalogName(reconciled.name);
  }, [
    openedProjectId,
    curatedLookupProjectId,
    selectedPlace.name,
    selectedPlace.bbox,
    gameTarget,
    atlas19Status,
    activeCatalogSlug,
    activeCatalogPbfKey,
    activeCatalogName,
  ]);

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

  // Per-ID non-aborting boundary hydration (P2-02/P2-B) with lat/lon proximity hints (P1-07)
  const boundaryInflightRef = useRef<Map<string, AbortController>>(new Map());
  const boundaryAttemptedRef = useRef<Set<string>>(new Set());
  const projectBoundaryAbortRef = useRef<AbortController | null>(null);
  const [serverSectorPlan, setServerSectorPlan] = useState<{
    key: string;
    plan: AtlasPlanSectorsResponse;
  } | null>(null);
  const [serverPlanError, setServerPlanError] = useState<{
    key: string;
    message: string;
  } | null>(null);

  useEffect(() => {
    const activeIds = new Set(selectedPlaces.map((p) => p.id));
    // Abort only requests for deselected places; NEVER abort sibling requests when one completes!
    for (const [pid, ctrl] of boundaryInflightRef.current.entries()) {
      if (!activeIds.has(pid)) {
        ctrl.abort();
        boundaryInflightRef.current.delete(pid);
      }
    }
    const missing = selectedPlaces.filter(
      (p) =>
        // Hydrate cities & regions without bundled borders AND upgrade non-antimeridian countries
        // from offline 50m Natural Earth to exact live OpenStreetMap administrative borders!
        (!p.geojson || (p.scope === "country" && Math.abs(p.bbox[3] - p.bbox[1]) < 160)) &&
        !dynamicBoundaries[p.id] &&
        !boundaryInflightRef.current.has(p.id) &&
        !boundaryAttemptedRef.current.has(p.id) &&
        !p.id.startsWith("custom_") &&
        !p.id.startsWith("box_") &&
        !p.id.startsWith("route_") &&
        !p.id.startsWith("home_") &&
        !p.id.startsWith("saved_") &&
        (p.scope === "region" || p.scope === "city" || p.scope === "country")
    );
    for (const p of missing) {
      const controller = new AbortController();
      boundaryInflightRef.current.set(p.id, controller);
      // For countries, p.parent is the continent ("Europe"), which Nominatim does not index as an address component.
      const query =
        p.scope === "country"
          ? p.name
          : p.parent
            ? `${p.name}, ${p.parent}`
            : p.name;
      // Pass bundled country bbox as clip hint so overseas territories (e.g. French Guiana)
      // never distort European/mainland country framing when hydrating OSM borders.
      const clipHint =
        p.scope === "country" && p.geojson && Math.abs(p.bbox[3] - p.bbox[1]) < 160
          ? p.bbox
          : undefined;
      fetchAtlasBoundary(
        query,
        p.scope,
        p.countryCode,
        controller.signal,
        p.center[0],
        p.center[1],
        clipHint
      )
        .then((outcome) => {
          // Only delete our own controller (never clobber a newer replacement controller! P2-B)
          if (boundaryInflightRef.current.get(p.id) === controller) {
            boundaryInflightRef.current.delete(p.id);
          }
          if (controller.signal.aborted) return;
          if (outcome.result?.geojson) {
            setDynamicBoundaries((prev) =>
              prev[p.id] ? prev : { ...prev, [p.id]: outcome.result!.geojson }
            );
          } else if (outcome.status === 404) {
            // Only suppress retries on definitive 404 (allow retry after transient 5xx/network failures! P2-B)
            boundaryAttemptedRef.current.add(p.id);
          }
        })
        .catch(() => {
          if (boundaryInflightRef.current.get(p.id) === controller) {
            boundaryInflightRef.current.delete(p.id);
          }
        });
    }
  }, [selectedPlaces, dynamicBoundaries]);

  useEffect(() => {
    const inflight = boundaryInflightRef.current;
    return () => {
      for (const ctrl of inflight.values()) {
        ctrl.abort();
      }
      inflight.clear();
      projectBoundaryAbortRef.current?.abort();
      pbfDownloadAbortRef.current?.abort();
      deltaCheckAbortRef.current?.abort();
      pbfDeltaAbortRef.current?.abort();
    };
  }, []);

  const effectivePbfPath = sourceKind === "pbf" ? pbfPath.trim() : "";
  const effectivePbfPathRef = useRef(effectivePbfPath);
  effectivePbfPathRef.current = effectivePbfPath;
  const missingPbfPath = sourceKind === "pbf" && effectivePbfPath.length === 0;

  const projectId = useMemo(
    () => openedProjectId ?? slugify(selectedPlace.name, selectedPlace.bbox),
    [openedProjectId, selectedPlace.name, selectedPlace.bbox]
  );
  const sectorAnchor = useMemo<[number, number]>(
    () => (homePin ? [homePin.lat, homePin.lon] : selectedPlace.center),
    [homePin, selectedPlace.center]
  );
  const activeBoundaryFp = useMemo(
    () => boundaryFingerprint(selectedPlace.geojson),
    [selectedPlace.geojson]
  );
  const rawSectorPlan = useMemo(
    () =>
      computePolygonSectorPlan(
        selectedPlace.geojson,
        selectedPlace.bbox,
        scale,
        fullCoverageMode ? MAX_SECTOR_BUDGET : maxTiles,
        sectorAnchor,
        true
      ),
    [selectedPlace.geojson, selectedPlace.bbox, scale, fullCoverageMode, maxTiles, sectorAnchor]
  );

  // Sync authoritative Rust sector plan so UI & backend agree 100% on counts, exactness, and ±180° preview (P1-01, P1-03)
  const serverPlanBudget = fullCoverageMode ? MAX_SECTOR_BUDGET : maxTiles;
  const serverPlanKey = useMemo(
    () =>
      selectedPlace.geojson
        ? `${activeBoundaryFp}|${scale}|${serverPlanBudget}|${sectorAnchor[0].toFixed(4)}|${sectorAnchor[1].toFixed(4)}`
        : "",
    [selectedPlace.geojson, activeBoundaryFp, scale, serverPlanBudget, sectorAnchor]
  );

  useEffect(() => {
    if (!selectedPlace.geojson || !serverPlanKey) {
      setServerSectorPlan(null);
      setServerPlanError(null);
      return;
    }
    const controller = new AbortController();
    const timer = setTimeout(() => {
      planAtlasSectors(
        {
          boundary_geojson: selectedPlace.geojson,
          anchor_lat: sectorAnchor[0],
          anchor_lon: sectorAnchor[1],
          scale,
          max_tiles: serverPlanBudget,
        },
        controller.signal
      )
        .then((res) => {
          if (controller.signal.aborted) return;
          if (res.ok) {
            setServerPlanError(null);
            setServerSectorPlan({ key: serverPlanKey, plan: res.plan });
          } else if (res.status === 400 || res.status === 422) {
            // Surface authoritative server rejection (e.g. work budget exceeded) instead of hiding behind optimistic local plan! (P1-D)
            setServerSectorPlan(null);
            setServerPlanError({ key: serverPlanKey, message: res.error });
          }
        })
        .catch(() => {
          // Offline or aborted; keep exact local TM planner
        });
    }, 100);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [selectedPlace.geojson, serverPlanKey, sectorAnchor, scale, serverPlanBudget]);

  const activeServerPlan =
    serverSectorPlan && serverSectorPlan.key === serverPlanKey
      ? serverSectorPlan.plan
      : null;
  const activeServerPlanError =
    serverPlanError && serverPlanError.key === serverPlanKey
      ? serverPlanError.message
      : null;

  const totalPlanSectors = activeServerPlan
    ? activeServerPlan.total_land_tiles
    : rawSectorPlan.totalSectors;
  const isPlanExact =
    !activeServerPlanError &&
    !rawSectorPlan.budgetExceeded &&
    (activeServerPlan ? activeServerPlan.is_exact : rawSectorPlan.isExact);

  const effectiveMaxTiles = fullCoverageMode
    ? Math.max(1, Math.min(MAX_SECTOR_BUDGET, totalPlanSectors))
    : Math.max(1, Math.min(MAX_SECTOR_BUDGET, maxTiles));
  const rectDims = useMemo(
    () => computeSectorGrid(selectedPlace.bbox, scale),
    [selectedPlace.bbox, scale]
  );
  // Sample by grouped sector (not flattened rect) so antimeridian-crossing sectors NEVER drop one fragment (P2-F)!
  const serverPreviewFeatures = useMemo<PolygonSectorFeature[] | null>(() => {
    if (!activeServerPlan) return null;
    const grouped = activeServerPlan.preview_sectors;
    const out: PolygonSectorFeature[] = [];
    if (grouped && grouped.length > 0) {
      const stride = grouped.length > 1500 ? Math.ceil(grouped.length / 1500) : 1;
      for (let i = 0; i < grouped.length; i += stride) {
        for (const [rs, rw, rn, re] of grouped[i]) {
          out.push({
            type: "Feature",
            properties: {},
            geometry: {
              type: "Polygon",
              coordinates: [
                [
                  [rw, rs],
                  [re, rs],
                  [re, rn],
                  [rw, rn],
                  [rw, rs],
                ],
              ],
            },
          });
        }
      }
      return out;
    }
    const rects = activeServerPlan.preview_rects;
    const stride = rects.length > 1500 ? Math.ceil(rects.length / 1500) : 1;
    for (let i = 0; i < rects.length; i += stride) {
      const [rs, rw, rn, re] = rects[i];
      out.push({
        type: "Feature",
        properties: {},
        geometry: {
          type: "Polygon",
          coordinates: [
            [
              [rw, rs],
              [re, rs],
              [re, rn],
              [rw, rn],
              [rw, rs],
            ],
          ],
        },
      });
    }
    return out;
  }, [activeServerPlan]);

  const gridStats = useMemo(
    () => ({
      widthKm: rectDims.widthKm,
      heightKm: rectDims.heightKm,
      totalSectors: totalPlanSectors,
      plannedSectors: activeServerPlan
        ? Math.min(activeServerPlan.selected_tiles, effectiveMaxTiles)
        : Math.min(rawSectorPlan.plannedSectors, effectiveMaxTiles),
      isPolygonFiltered: rawSectorPlan.isPolygonFiltered,
      isExact: isPlanExact,
      coveredKmW: rawSectorPlan.coveredKmW,
      coveredKmH: rawSectorPlan.coveredKmH,
      features: serverPreviewFeatures ?? rawSectorPlan.features,
    }),
    [
      rectDims,
      totalPlanSectors,
      activeServerPlan,
      effectiveMaxTiles,
      rawSectorPlan,
      isPlanExact,
      serverPreviewFeatures,
    ]
  );
  const activeCachedPbfEntry = useMemo(
    () =>
      effectivePbfPath
        ? (savedPbfEntries.find((e) =>
            isSameLocalPath(e.path, effectivePbfPath, caseInsensitivePaths)
          ) ?? null)
        : null,
    [savedPbfEntries, effectivePbfPath, caseInsensitivePaths]
  );

  const activePbfGenerationKey = useMemo(
    () =>
      sourceKind === "pbf" && effectivePbfPath
        ? computePbfGenerationKey(activeCachedPbfEntry, deltaCheckResult)
        : "none",
    [sourceKind, effectivePbfPath, activeCachedPbfEntry, deltaCheckResult]
  );

  const hasRealBoundary = Boolean(selectedPlace.geojson);
  const desiredBuildKey = useMemo(
    () =>
      makeBuildKey(
        projectId,
        selectedPlace.bbox,
        scale,
        preset,
        effectiveMaxTiles,
        offlineDemo,
        effectivePbfPath,
        homePin,
        activeRoute?.points ?? null,
        hasRealBoundary,
        clipToBoundary,
        activeBoundaryFp,
        selectedPlace.center,
        activePbfGenerationKey,
        includeSatelliteAerial
      ),
    [
      projectId,
      selectedPlace.bbox,
      selectedPlace.center,
      scale,
      preset,
      effectiveMaxTiles,
      offlineDemo,
      effectivePbfPath,
      activePbfGenerationKey,
      homePin,
      activeRoute,
      hasRealBoundary,
      clipToBoundary,
      activeBoundaryFp,
      includeSatelliteAerial,
    ]
  );
  const hasFreshBuild = lastBuildKey !== null && lastBuildKey === desiredBuildKey;
  const currentScsExportKey = `${desiredBuildKey}|${gameTarget}|${dlcMode}|${perfTier}|${buildingBudget}`;
  const currentScsExportKeyRef = useRef(currentScsExportKey);
  currentScsExportKeyRef.current = currentScsExportKey;
  const selectedPlaceBboxRef = useRef(selectedPlace.bbox);
  selectedPlaceBboxRef.current = selectedPlace.bbox;
  const selectedPlaceGeojsonRef = useRef<unknown>(selectedPlace.geojson);
  selectedPlaceGeojsonRef.current = selectedPlace.geojson;
  const hasExportedCurrentGame =
    hasFreshBuild && lastExportedScsKey === currentScsExportKey;
  const plannedSectors = gridStats.plannedSectors;
  const exceedsLiveOverpassCap =
    !offlineDemo && sourceKind === "live" && plannedSectors > MAX_LIVE_OVERPASS_SECTORS;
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
  const recommendedPbfExtract = useMemo<PbfCatalogEntry | null>(() => {
    if (pbfCatalog.length === 0) return null;
    const byKey = new Map(pbfCatalog.map((e) => [e.key.toUpperCase(), e]));
    const continentKeyForName = (cont?: string): string | null => {
      switch ((cont ?? "").toLowerCase()) {
        case "europe":
          return "EUROPE";
        case "north america":
        case "north_america":
          return "NORTH_AMERICA";
        case "south america":
        case "south_america":
          return "SOUTH_AMERICA";
        case "asia":
          return "ASIA";
        case "africa":
          return "AFRICA";
        case "oceania":
          return "OCEANIA";
        case "antarctica":
          return "ANTARCTICA";
        case "earth":
          return "EARTH";
        default:
          return null;
      }
    };

    // P3-P2-05: Retain curated region's required pbf_key independently of transient Atlas status!
    const effectiveCatalogPbfKey =
      activeCatalogPbfKey ??
      (activeCatalogSlug
        ? (atlas19Status?.catalog.find((c) => c.slug === activeCatalogSlug)?.pbf_key ?? null)
        : null);

    return resolvePreferredPbfExtract({
      pbfCatalog,
      activeCatalogPbfKey: effectiveCatalogPbfKey,
      selectedPlaces,
      fallbackCountryCode: selectedPlace.countryCode,
      continentKeyForName,
      countryContinentForCode: (cc) => getCountryBoundary(cc)?.cont,
    });
  }, [
    pbfCatalog,
    activeCatalogPbfKey,
    activeCatalogSlug,
    atlas19Status,
    selectedPlaces,
    selectedPlace.countryCode,
  ]);

  const preBuildPbfCoverageWarning = useMemo(() => {
    if (sourceKind !== "pbf") return null;
    const effectiveKey =
      activeCatalogPbfKey ??
      (activeCatalogSlug
        ? (atlas19Status?.catalog.find((c) => c.slug === activeCatalogSlug)?.pbf_key ?? null)
        : null);
    const effectiveName =
      activeCatalogName ??
      (activeCatalogSlug
        ? (atlas19Status?.catalog.find((c) => c.slug === activeCatalogSlug)?.name ?? null)
        : null);
    return checkCuratedPbfCoverageWarning({
      activeCatalogName: effectiveName,
      activeCatalogPbfKey: effectiveKey,
      pbfPath,
      pbfCatalog,
    });
  }, [sourceKind, activeCatalogPbfKey, activeCatalogName, activeCatalogSlug, atlas19Status, pbfPath, pbfCatalog]);

  const canDownloadGeofabrik =
    Boolean(recommendedPbfExtract) ||
    (selectedPlaces.length === 1 &&
      Boolean(selectedPlace.countryCode) &&
      supportedGeofabrik.includes(selectedPlace.countryCode!.toUpperCase()));

  const outputSizeEstimate = useMemo(
    () =>
      estimateWorldOutputSizes({
        plannedSectors,
        scale,
        preset,
        offlineDemo,
        pluginId: selectedPlugin,
        perfTier,
        buildingBudget,
        minecraftScale,
      }),
    [
      plannedSectors,
      scale,
      preset,
      offlineDemo,
      selectedPlugin,
      perfTier,
      buildingBudget,
      minecraftScale,
    ]
  );

  const activeExporterLabel = useMemo(() => {
    if (selectedPlugin === "scs") return gameTarget.toUpperCase();
    if (selectedPlugin === "gltf") return "glTF";
    if (selectedPlugin === "beamng") return "BeamNG";
    if (selectedPlugin === "minecraft") return `MC 1:${minecraftScale}`;
    if (selectedPlugin === "fs25") return "FS25";
    return selectedPlugin.toUpperCase();
  }, [selectedPlugin, gameTarget, minecraftScale]);

  useEffect(() => {
    setConfirmLargePbfKey(null);
  }, [selectedPlace.id]);

  const refreshPbfCatalog = useCallback(async () => {
    const items = await getGeofabrikCatalog();
    setPbfCatalog(items);
  }, []);

  // P5-02 & P6-02: Single FIFO queue serializing ALL settings reads (startup hydration, refresh)
  // AND writes with monotonic operation sequence IDs so settings ops predating a newer generation
  // discovery can NEVER regress cached PBF metadata or restore stale export freshness!
  const enqueueSettingsOp = useCallback(
    <T,>(op: (opSeq: number) => Promise<T>): Promise<T> => {
      const opSeq = ++settingsOpSeqRef.current;
      const next = settingsQueueRef.current.then(() => op(opSeq));
      settingsQueueRef.current = next.then(
        () => undefined,
        () => undefined
      );
      return next;
    },
    []
  );

  // P5-01, P5-02 & P6-02: Central monotonic settings snapshot applier; refuses to regress cached
  // PBF metadata or clobber delta checks when `opSeq` predates an accepted generation discovery,
  // and immediately invalidates in-flight checks if the active PBF's generation changed on disk!
  const applySettingsSnapshot = useCallback(
    (res: AppSettingsResponse, opSeq: number): boolean => {
      if (
        settingsRevisionRef.current !== null &&
        res.settings.revision < settingsRevisionRef.current
      ) {
        return false;
      }
      // Always advance revision monotonically so subsequent writes avoid unnecessary 409s
      settingsRevisionRef.current = res.settings.revision;
      // P6-02: If a newer generation discovery/build occurred AFTER this settings op was enqueued,
      // do NOT overwrite `savedPbfEntries` or clear the newer `deltaCheckResult` with older cache state!
      if (opSeq <= minAuthoritativeSettingsOpSeqRef.current) {
        return false;
      }
      const activePath = effectivePbfPathRef.current;
      const prevActive = activePath
        ? savedPbfEntriesRef.current.find((e) =>
            isSameLocalPath(e.path, activePath, caseInsensitivePathsRef.current)
          ) ?? null
        : null;
      const nextActive = activePath
        ? res.cached_pbfs.find((e) =>
            isSameLocalPath(e.path, activePath, res.case_insensitive_paths)
          ) ?? null
        : null;
      // P7-03: Normalize BOTH previous and next missing entries identically to "none" so an
      // unchanged missing->missing snapshot never spuriously aborts an in-flight recovery check!
      const prevKey =
        prevActive && prevActive.exists
          ? computePbfGenerationKey(prevActive, null)
          : "none";
      const nextKey =
        nextActive && nextActive.exists ? computePbfGenerationKey(nextActive, null) : "none";

      settingsEpochRef.current += 1;
      savedPbfEntriesRef.current = res.cached_pbfs;
      caseInsensitivePathsRef.current = res.case_insensitive_paths;
      setCaseInsensitivePaths(res.case_insensitive_paths);
      setSavedPbfEntries(res.cached_pbfs);
      setSavedPbfMissing(res.saved_pbf_missing);

      // P4-03: Discard any delta check superseded by a newer on-disk generation!
      setDeltaCheckResult((prev) =>
        reconcileDeltaCheckWithCachedPbfs(
          prev,
          res.cached_pbfs,
          res.case_insensitive_paths
        )
      );
      // P5-01: Abort any in-flight delta check computed against a superseded generation!
      if (activePath && prevKey !== nextKey && (prevKey !== "none" || nextKey !== "none")) {
        deltaCheckSeqRef.current += 1;
        deltaCheckAbortRef.current?.abort();
        deltaCheckAbortRef.current = null;
        setCheckingDelta(false);
      }
      return true;
    },
    []
  );

  const refreshAppSettings = useCallback(() => {
    return enqueueSettingsOp(async (opSeq) => {
      const res = await getAppSettings();
      if (!res) return null;
      applySettingsSnapshot(res, opSeq);
      return res;
    });
  }, [enqueueSettingsOp, applySettingsSnapshot]);

  const persistSettings = useCallback(
    (patch: UpdateAppSettingsRequest, opts?: { silent?: boolean }) => {
      // Serialize settings writes strictly in FIFO order alongside reads with revision checks (P1-07/P5-02)
      void enqueueSettingsOp(async (opSeq) => {
        const tryPut = async () => {
          const payload: UpdateAppSettingsRequest = {
            ...patch,
            ...(settingsRevisionRef.current !== null
              ? { expected_revision: settingsRevisionRef.current }
              : {}),
          };
          const res = await updateAppSettings(payload);
          if (res) {
            applySettingsSnapshot(res, opSeq);
            if (
              patch.default_pbf_path &&
              res.settings.default_pbf_path &&
              effectivePbfPathRef.current === patch.default_pbf_path &&
              res.settings.default_pbf_path !== patch.default_pbf_path
            ) {
              effectivePbfPathRef.current = res.settings.default_pbf_path;
              setPbfPath(res.settings.default_pbf_path);
            }
          }
        };
        try {
          await tryPut();
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          // Re-sync revision once on 409 conflict (e.g. concurrent PBF download updated settings.json)
          if (msg.includes("revision mismatch") || msg.includes("409")) {
            const fresh = await getAppSettings();
            if (fresh) {
              applySettingsSnapshot(fresh, opSeq);
              try {
                await tryPut();
                return;
              } catch (retryErr) {
                if (!opts?.silent) {
                  reportStatus(
                    `Could not save Studio preference: ${retryErr instanceof Error ? retryErr.message : String(retryErr)}`
                  );
                }
                return;
              }
            }
          }
          if (!opts?.silent) {
            reportStatus(`Could not save Studio preference: ${msg}`);
          }
        }
      });
    },
    [enqueueSettingsOp, applySettingsSnapshot, reportStatus]
  );

  // P1-05: Abort any in-flight delta check and clear stale results whenever the selected PBF changes!
  useEffect(() => {
    deltaCheckSeqRef.current += 1;
    deltaCheckAbortRef.current?.abort();
    deltaCheckAbortRef.current = null;
    setCheckingDelta(false);
    setDeltaCheckResult((prev) =>
      prev && isSameLocalPath(prev.path, effectivePbfPath, caseInsensitivePaths)
        ? prev
        : null
    );
  }, [effectivePbfPath, caseInsensitivePaths]);

  const deltaStatusBadge = useMemo(
    () => resolveDeltaStatusBadge(activeCachedPbfEntry, deltaCheckResult),
    [activeCachedPbfEntry, deltaCheckResult]
  );

  useEffect(() => {
    let settingsCancelled = false;
    void enqueueSettingsOp(async (opSeq) => {
      const res = await getAppSettings();
      if (settingsCancelled || !res) return;
      const cacheApplied = applySettingsSnapshot(res, opSeq);
      // P7-04: Always hydrate untouched startup preferences (theme, gameTarget, streams, autoInstall)
      // even if an intervening PBF op fenced cache metadata, while preserving dirty-field protection!
      if (startupPreferencesHydratedRef.current) return;
      startupPreferencesHydratedRef.current = true;
      const hydrated = resolveStartupPbfHydration(res);
      const dirty = dirtySettingsFieldsRef.current;
      if (cacheApplied && !dirty.has("pbfPath")) setPbfPath(hydrated.pbfPath);
      if (cacheApplied && !dirty.has("sourceKind")) {
        setSourceKind(hydrated.sourceKind);
        setOfflineDemo(hydrated.offlineDemo);
      }
      if (!dirty.has("pbfStreams")) setPbfStreams(hydrated.pbfStreams);
      if (!dirty.has("gameTarget")) setGameTarget(hydrated.gameTarget);
      if (!dirty.has("theme")) setTheme(hydrated.theme);
      if (!dirty.has("atlas19AutoInstall")) {
        setAtlas19AutoInstallByGame(hydrated.atlas19AutoInstallByGame);
      }
      if (cacheApplied && hydrated.notice && !dirty.has("pbfPath") && !dirty.has("sourceKind")) {
        reportStatus(hydrated.notice);
      }
      // Persist auto-detected cached PBF so subsequent launches keep it immediately
      if (
        cacheApplied &&
        !res.settings.default_pbf_path &&
        hydrated.pbfPath &&
        !dirty.has("pbfPath") &&
        !dirty.has("sourceKind")
      ) {
        persistSettings(
          {
            default_pbf_path: hydrated.pbfPath,
            preferred_source_kind: hydrated.sourceKind,
          },
          { silent: true }
        );
      }
    });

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
    void refreshPbfCatalog();

    void refreshProjects();
    void checkAppUpdate(false).then((info) => {
      if (info) setAppUpdate(info);
    });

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
        if (parsed.progress) {
          const pid = parsed.progress.project_id;
          const matchesActive = progressFrameMatchesActive(
            pid,
            activeBuildProjectIdRef.current,
            downloadingPbfKeyRef.current,
            updatingAppRef.current,
            activeDeltaOpRef.current?.opId ?? null
          );
          if (!matchesActive) {
            return;
          }
          setProgress(parsed.progress);
          // Update status line live in place without spamming duplicate lines into Activity Log (P2-4)
          setStatusLine(parsed.text);
          const dec = nextProgressLogDecision(
            lastLoggedProgressKeyRef.current,
            lastLoggedCompletedKeyRef.current,
            pid,
            parsed.progress.stage,
            parsed.progress.pct
          );
          lastLoggedProgressKeyRef.current = dec.nextStageKey;
          lastLoggedCompletedKeyRef.current = dec.nextCompletedKey;
          if (dec.shouldLog) {
            setActivityLog((prev) =>
              [{ ts: formatNow(), message: parsed.text }, ...prev].slice(0, LOG_RING_LIMIT)
            );
          }
          return;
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
      settingsCancelled = true;
      disposed = true;
      if (retryTimer) clearTimeout(retryTimer);
      if (ws) ws.close();
    };
  }, [persistSettings, refreshPbfCatalog, refreshProjects, reportStatus]);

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
              recommendedScale: "OneToNineteen",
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
    projectBoundaryAbortRef.current?.abort();
    if (!preserveHomePin) {
      cancelPendingHomeSearch();
      setHomePin(null);
    }
    if (!preserveRoute) {
      cancelPendingRoutePlan();
      setActiveRoute(null);
    }
    setOpenedProjectId(null);
    setCuratedLookupProjectId(null);
    setActiveCatalogSlug(null);
    setActiveCatalogPbfKey(null);
    setActiveCatalogName(null);
    setSelectedPlaces([place]);
    if (!preserveScale) {
      setScale("OneToNineteen");
    }
    setLastBuildKey(null);
    setLastExportedScsKey(null);
    setScsValidation(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
    setPartialCoverageWarning(null);
    setAttribution([]);
    setHasNc(false);
    const activeScale = preserveScale ? scale : "OneToNineteen";
    reportStatus(
      `Selected ${place.name} (${place.scope}) · ${formatScale(activeScale)}`
    );
  };

  const togglePlace = (place: AtlasPlace) => {
    projectBoundaryAbortRef.current?.abort();
    cancelPendingHomeSearch();
    cancelPendingRoutePlan();
    setHomePin(null);
    setActiveRoute(null);
    setOpenedProjectId(null);
    setCuratedLookupProjectId(null);
    setActiveCatalogSlug(null);
    setActiveCatalogPbfKey(null);
    setActiveCatalogName(null);
    setScale("OneToNineteen");
    setLastBuildKey(null);
    setLastExportedScsKey(null);
    setScsValidation(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
    setPartialCoverageWarning(null);
    setAttribution([]);
    setHasNc(false);
    setSelectedPlaces((prev) => {
      const exists = prev.some((p) => p.id === place.id);
      const next = exists
        ? prev.filter((p) => p.id !== place.id)
        : [...prev, place];
      return next.length > 0 ? next : [place];
    });
  };

  const handleSourceChange = (next: DataSourceKind) => {
    if (applyingDelta) return;
    dirtySettingsFieldsRef.current.add("sourceKind");
    const tr = computeDataSourceChangeTransition(next, curatedLookupProjectId);
    setOpenedProjectId(tr.openedProjectId);
    setCuratedLookupProjectId(tr.curatedLookupProjectId);
    setSourceKind(tr.sourceKind);
    setOfflineDemo(tr.offlineDemo);
    persistSettings({ preferred_source_kind: next });
  };

  const applyHomePin = (lat: number, lon: number, label: string) => {
    const cleanLabel = label.trim().slice(0, 48) || "My Home";
    setHomePin({ lat, lon, label: cleanLabel });
    setScsValidation(null);
    setLastExportedScsKey(null);
    const [south, west, north, east] = selectedPlaceBboxRef.current;
    const activeGeom = selectedPlaceGeojsonRef.current;
    const parsedPolys = activeGeom ? parseBoundaryPolygons(activeGeom) : [];
    const insideCurrent =
      parsedPolys.length > 0
        ? pointInParsedPolygons(lon, lat, parsedPolys)
        : lat >= south && lat <= north && lon >= west && lon <= east;
    if (!insideCurrent) {
      const bbox = scaleAwareClickBbox(lat, lon, "OneToNineteen");
      const custom: AtlasPlace = {
        id: `home_${lat.toFixed(4)}_${lon.toFixed(4)}`,
        // Privacy (P0-02): keep public project/export name neutral rather than embedding street-level lat/lon!
        name: cleanLabel,
        scope: "city",
        areaKm2: 76 * 76,
        recommendedScale: "OneToNineteen",
        bbox,
        center: [lat, lon],
      };
      setScale("OneToNineteen");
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

  const handleSelectCountry = (
    boundaryId: string,
    iso: string,
    name: string,
    lat: number,
    lon: number
  ) => {
    const upperId = boundaryId.toUpperCase();
    const upperIso = iso.toUpperCase();
    // Only reuse built-in ATLAS_PLACES preset when boundaryId matches primary ISO (never collapse CY_N_CYPRUS -> CY! P2-01)
    if (upperId === upperIso) {
      const existing = ATLAS_PLACES.find(
        (p) => p.scope === "country" && p.countryCode?.toUpperCase() === upperIso
      );
      if (existing) {
        selectPlace(existing);
        return;
      }
    }
    const boundary = getCountryBoundaryById(upperId) ?? getCountryBoundary(upperIso);
    if (!boundary) {
      handleMapClick(lat, lon);
      return;
    }
    const [s, w, n, e] = boundary.bbox;
    const heightKm = Math.abs(n - s) * 111.32;
    const widthKm =
      Math.abs(e - w) * 111.32 * Math.max(Math.cos((((s + n) * 0.5) * Math.PI) / 180), 0.15);
    const approxArea = Math.max(10, Math.round(widthKm * heightKm * 0.55));
    const place: AtlasPlace = {
      id: `country_${boundary.boundaryId.toLowerCase()}`,
      name: boundary.name || name,
      parent: boundary.cont,
      scope: "country",
      countryCode: upperIso,
      areaKm2: approxArea,
      recommendedScale: "OneToNineteen",
      bbox: boundary.bbox,
      center: [(s + n) * 0.5, (w + e) * 0.5],
      geojson: boundary.geom,
    };
    selectPlace(place);
  };

  const handleCoverFullSelection = () => {
    if (gridStats.isExact && gridStats.totalSectors <= MAX_SECTOR_BUDGET) {
      setFullCoverageMode(true);
      setMaxTiles(gridStats.totalSectors);
      reportStatus(
        `Full 100% coverage enabled (${gridStats.totalSectors.toLocaleString()} exact land sectors at ${formatScale(scale)}).`
      );
    } else {
      void handleOpenAtlas19FromBanner();
    }
  };

  const handleMapClick = (lat: number, lon: number) => {
    // P2-03: New custom map clicks always start at standard ETS2/ATS 1:19 scale (never inherit a legacy project scale).
    const bbox = scaleAwareClickBbox(lat, lon, "OneToNineteen");
    const sideKm = 4 * scaleDivisor("OneToNineteen");
    const label = formatCustomPlaceName(lat, lon);
    const custom: AtlasPlace = {
      id: `custom_${lat.toFixed(4)}_${lon.toFixed(4)}`,
      name: label,
      scope: sideKm >= 40 ? "region" : "city",
      areaKm2: Math.round(sideKm * sideKm),
      recommendedScale: "OneToNineteen",
      bbox,
      center: [lat, lon],
    };
    selectPlace(custom, false);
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
      recommendedScale: "OneToNineteen",
      bbox,
      center: [centerLat, centerLon],
    };
    selectPlace(custom, false);
    reportStatus(
      `Custom box selected (${widthKm.toFixed(1)} × ${heightKm.toFixed(1)} km · ${areaKm2.toLocaleString()} km² · 1:19)`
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
          max_tiles: effectiveMaxTiles,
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
    projectBoundaryAbortRef.current?.abort();
    const fallbackBbox = scaleAwareClickBbox(proj.origin_lat, proj.origin_lon, proj.scale);
    const bbox = proj.selection_bbox ?? proj.bbox ?? fallbackBbox;
    const center: [number, number] =
      proj.selection_center ?? [(bbox[0] + bbox[2]) * 0.5, (bbox[1] + bbox[3]) * 0.5];
    const restoredPlace: AtlasPlace = {
      id: `saved_${proj.id}`,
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
    const restoredOfflineDemo = Boolean(proj.offline_demo);
    const restoredPbfPath = proj.pbf_path?.trim() ?? "";
    const restoredSourceKind: DataSourceKind = restoredOfflineDemo
      ? "demo"
      : restoredPbfPath
        ? "pbf"
        : "live";
    const restoredClip = proj.clip_to_boundary ?? true;
    const restoredIncludeNonCommercial = proj.include_non_commercial === true;
    const expectsBoundary = Boolean(proj.has_boundary);
    const boundaryMissing = Boolean(proj.boundary_missing);
    const hasCompleteMetadata =
      !boundaryMissing &&
      proj.metadata_consistent === true &&
      proj.selection_bbox != null &&
      proj.selection_center != null &&
      typeof proj.offline_demo === "boolean" &&
      typeof proj.include_non_commercial === "boolean";

    setOpenedProjectId(proj.id);
    setCuratedLookupProjectId(proj.id);
    // NEW-P2-03: Preserve curated catalog identity when reopening an already-registered Atlas project!
    const matchedAtlasPart =
      atlas19Status?.game_target === gameTarget
        ? atlas19Status.parts.find((p) => p.project_id === proj.id && Boolean(p.catalog_slug))
        : undefined;
    const matchedCatalog = matchedAtlasPart?.catalog_slug
      ? atlas19Status?.catalog.find((c) => c.slug === matchedAtlasPart.catalog_slug)
      : undefined;
    setActiveCatalogSlug(matchedAtlasPart?.catalog_slug ?? null);
    setActiveCatalogPbfKey(matchedCatalog?.pbf_key ?? null);
    setActiveCatalogName(matchedCatalog?.name ?? null);
    setSelectedPlaces([restoredPlace]);
    setHomePin(restoredPin);
    setActiveRoute(restoredRoute);
    setScale(proj.scale);
    setPreset(proj.preset);
    setFullCoverageMode(false);
    setMaxTiles(nextMaxTiles);
    setClipToBoundary(restoredClip);
    setIncludeSatelliteAerial(restoredIncludeNonCommercial);
    // P2-01: Mark source/path fields dirty so delayed startup hydration never clobbers reopened project state!
    dirtySettingsFieldsRef.current.add("pbfPath");
    dirtySettingsFieldsRef.current.add("sourceKind");
    setOfflineDemo(restoredOfflineDemo);
    setSourceKind(restoredSourceKind);
    setPbfPath(restoredPbfPath);
    setBuiltProjectId(proj.id);
    setBuiltTiles(proj.tiles);
    setBuiltBuildingCount(proj.building_count ?? 0);
    setScsValidation(null);
    setLastExportedScsKey(null);
    setDriveDeliveryConfirmed(false);
    setSaveReloadConfirmed(false);
    setAttribution(proj.attribution ?? []);
    setHasNc(Boolean(proj.has_non_commercial));
    setActiveTile(proj.tiles.length > 1 ? ALL_SECTORS_TILE_ID : (proj.tiles[0] ?? "t+0000+0000"));
    setGlbVersion(Date.now());

    // P1-04: ONLY bind reopened PBF project freshness to the EXACT generation key recorded when that
    // project was built (`proj.pbf_generation_key`), NEVER to the currently cached PBF generation!
    const pbfGenKeyKnown =
      restoredSourceKind !== "pbf" || Boolean(proj.pbf_generation_key);
    const restoredPbfGenKey =
      restoredSourceKind === "pbf" ? (proj.pbf_generation_key ?? "") : "none";

    // Never mark a reopened project fresh unless its full geometry, anchor & source state are restored (P1-06/P1-G)!
    if (boundaryMissing) {
      setLastBuildKey(null);
      reportStatus(
        `Opened "${proj.selection_name}" (saved boundary file missing — rebuild before exporting).`
      );
    } else if (expectsBoundary) {
      setLastBuildKey(null);
      const ctrl = new AbortController();
      projectBoundaryAbortRef.current = ctrl;
      void getProjectBoundary(proj.id, ctrl.signal).then((geom) => {
        if (ctrl.signal.aborted || !geom) return;
        const restoredWithGeom: AtlasPlace = { ...restoredPlace, geojson: geom };
        setSelectedPlaces([restoredWithGeom]);
        if (hasCompleteMetadata && pbfGenKeyKnown) {
          setLastBuildKey(
            makeBuildKey(
              proj.id,
              bbox,
              proj.scale,
              proj.preset,
              nextMaxTiles,
              restoredOfflineDemo,
              restoredSourceKind === "pbf" ? restoredPbfPath : "",
              restoredPin,
              restoredRoutePoints,
              true,
              restoredClip,
              boundaryFingerprint(geom),
              center,
              restoredPbfGenKey,
              restoredIncludeNonCommercial
            )
          );
        }
      });
    } else if (hasCompleteMetadata && pbfGenKeyKnown) {
      setLastBuildKey(
        makeBuildKey(
          proj.id,
          bbox,
          proj.scale,
          proj.preset,
          nextMaxTiles,
          restoredOfflineDemo,
          restoredSourceKind === "pbf" ? restoredPbfPath : "",
          restoredPin,
          restoredRoutePoints,
          false,
          false,
          "none",
          center,
          restoredPbfGenKey,
          restoredIncludeNonCommercial
        )
      );
    } else {
      setLastBuildKey(null);
    }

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
        setAttribution([]);
        setHasNc(false);
      }
      if (openedProjectId === id) {
        setOpenedProjectId(null);
      }
      if (curatedLookupProjectId === id) {
        setCuratedLookupProjectId(null);
      }
      reportStatus(ev.message || `Deleted project ${id}`);
      await refreshProjects();
    } catch (err) {
      reportStatus(`Delete error: ${String(err)}`);
    }
  };

  const handleCancelBuild = async () => {
    // P2-03: If a 1:19 batch is running, route ANY visible Cancel button through full batch cancellation
    // so part N+1 never starts automatically after cancelling part N!
    if (atlas19BatchRunningRef.current) {
      atlas19CancelNowRef.current = true;
      atlas19StopAfterRef.current = true;
      setAtlas19Batch((prev) =>
        prev
          ? {
              ...prev,
              stopAfterCurrent: true,
              currentStage:
                prev.phase === "building"
                  ? "Cancelling active part..."
                  : "Stopping after atomic step...",
            }
          : prev
      );
    }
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
      const builtIncludeNonCommercial = includeSatelliteAerial;
      const res = await buildProject(buildTargetId, {
        origin_lat: selectedPlace.center[0],
        origin_lon: selectedPlace.center[1],
        scale,
        preset,
        include_non_commercial: builtIncludeNonCommercial,
        offline_demo: offlineDemo,
        selection_name: selectedPlace.name,
        selection_scope: selectedPlace.scope,
        bbox: selectedPlace.bbox,
        max_tiles: effectiveMaxTiles,
        pbf_path: effectivePbfPath || undefined,
        spawn_lat: homePin?.lat,
        spawn_lon: homePin?.lon,
        spawn_label: homePin?.label,
        route_waypoints: activeRoute?.points,
        boundary_geojson: selectedPlace.geojson,
        clip_to_boundary: hasRealBoundary ? clipToBoundary : false,
      });
      setBuiltProjectId(res.project_id);
      setBuiltTiles(res.tiles);
      setBuiltBuildingCount(res.building_count);
      setScsValidation(null);
      setActiveTile(
        res.tiles.length > 1 ? ALL_SECTORS_TILE_ID : (res.tiles[0] ?? "t+0000+0000")
      );
      setGlbVersion(Date.now());
      const canonicalBuiltPbfPath = res.pbf_path?.trim() || effectivePbfPath;
      if (
        res.pbf_path &&
        effectivePbfPath &&
        effectivePbfPathRef.current === effectivePbfPath &&
        canonicalBuiltPbfPath !== effectivePbfPath
      ) {
        // P8-01, P9-01 & P9-02: Adopt exact server-confirmed canonical PBF path (including case/slash
        // normalization for makeBuildKey parity) ONLY if the user has not edited the path mid-build!
        dirtySettingsFieldsRef.current.add("pbfPath");
        effectivePbfPathRef.current = canonicalBuiltPbfPath;
        setPbfPath(canonicalBuiltPbfPath);
      }
      const resolvedBuiltKey =
        res.pbf_generation_key && canonicalBuiltPbfPath
          ? makeBuildKey(
              buildTargetId,
              selectedPlace.bbox,
              scale,
              preset,
              effectiveMaxTiles,
              offlineDemo,
              canonicalBuiltPbfPath,
              homePin,
              activeRoute?.points ?? null,
              hasRealBoundary,
              clipToBoundary,
              activeBoundaryFp,
              selectedPlace.center,
              res.pbf_generation_key,
              builtIncludeNonCommercial
            )
          : buildKeySnapshot;
      if (canonicalBuiltPbfPath) {
        // P7-01 & P8-01: Clear freshness first, fence earlier settings ops, reconcile authoritatively,
        // and ONLY publish the new build key once refreshed on-disk metadata confirms the exact generation!
        setLastBuildKey(null);
        setLastExportedScsKey(null);
        setScsValidation(null);
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        deltaCheckSeqRef.current += 1;
        deltaCheckAbortRef.current?.abort();
        deltaCheckAbortRef.current = null;
        setCheckingDelta(false);
        setDeltaCheckResult((prev) =>
          res.pbf_generation_key &&
          prev?.pbf_generation_key &&
          prev.pbf_generation_key === res.pbf_generation_key
            ? prev
            : null
        );
        const refreshed = await refreshAppSettings();
        const confirmed = refreshed?.cached_pbfs.find((e) =>
          isSameLocalPath(e.path, canonicalBuiltPbfPath, refreshed.case_insensitive_paths)
        );
        if (
          res.pbf_generation_key &&
          confirmed?.exists &&
          confirmed.pbf_generation_key === res.pbf_generation_key
        ) {
          setLastBuildKey(resolvedBuiltKey);
        }
      } else {
        setLastBuildKey(buildKeySnapshot);
      }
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
      // P1-01: Invalidate build & export freshness on EVERY failed rebuild (both PBF and non-PBF)
      // so interrupted/failed builds can never leave stale freshness or consent metadata live!
      setLastBuildKey(null);
      setLastExportedScsKey(null);
      setScsValidation(null);
      if (effectivePbfPath) {
        // P7-01: On PBF build failure, fence earlier settings ops and reconcile on-disk PBF metadata!
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        deltaCheckSeqRef.current += 1;
        deltaCheckAbortRef.current?.abort();
        deltaCheckAbortRef.current = null;
        setCheckingDelta(false);
        setDeltaCheckResult(null);
        void refreshAppSettings();
      }
      void refreshProjects();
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

  const handleCheckAppUpdate = async (manual = true) => {
    if (checkingUpdate) return;
    setCheckingUpdate(true);
    try {
      const info = await checkAppUpdate(manual);
      if (info) {
        setAppUpdate(info);
        if (info.update_available) {
          setUpdatePanelOpen(true);
          reportStatus(
            `Update available: WorldForge Studio v${info.latest_version} (upgrades in-place, keeps all maps & .osm.pbf files).`
          );
        } else if (manual) {
          if (info.check_error) {
            reportStatus(`Update check skipped (${info.check_error}).`);
          } else {
            reportStatus(`WorldForge Studio v${info.current_version} is up to date.`);
          }
        }
      }
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleInstallAppUpdate = async () => {
    if (updatingApp || busy) return;
    lastLoggedProgressKeyRef.current = null;
    lastLoggedCompletedKeyRef.current = null;
    updatingAppRef.current = true;
    setUpdatingApp(true);
    setBusy(true);
    setBusyLabel("Downloading verified update...");
    try {
      const res = await installAppUpdate();
      if (res.launched) {
        reportStatus(
          `WorldForge Studio v${res.version} verified (SHA-256 OK) and installer launched — upgrades in-place without uninstalling.`
        );
      } else {
        reportStatus(
          `WorldForge Studio v${res.version} verified at ${res.installer_path} (SHA-256 OK).`
        );
      }
      setUpdatePanelOpen(false);
    } catch (err) {
      reportStatus(`App update error: ${String(err)}`);
    } finally {
      updatingAppRef.current = false;
      lastLoggedProgressKeyRef.current = null;
      lastLoggedCompletedKeyRef.current = null;
      setUpdatingApp(false);
      setBusy(false);
      setProgress((prev) => (prev?.project_id === "app_update" ? null : prev));
    }
  };

  const handlePbfStreamsChange = (streams: number) => {
    dirtySettingsFieldsRef.current.add("pbfStreams");
    setPbfStreams(streams);
    persistSettings({ pbf_streams: streams });
  };

  const handleSelectSavedPbf = (targetPath: string) => {
    if (applyingDelta) return;
    const clean = targetPath.trim();
    if (!clean) return;
    dirtySettingsFieldsRef.current.add("pbfPath");
    dirtySettingsFieldsRef.current.add("sourceKind");
    setPbfPath(clean);
    setSourceKind("pbf");
    setOfflineDemo(false);
    setDeltaCheckResult(null);
    persistSettings({ default_pbf_path: clean, preferred_source_kind: "pbf" });
    const fname = clean.replace(/\\/g, "/").split("/").pop() ?? clean;
    reportStatus(`Selected saved Local .osm.pbf: ${fname}`);
  };

  const handleCommitManualPbfPath = (raw: string) => {
    if (applyingDelta) return;
    const clean = raw.trim();
    dirtySettingsFieldsRef.current.add("pbfPath");
    if (!clean) {
      // P2-02: Surface validation/storage failures explicitly for user-initiated manual edits!
      persistSettings({ clear_default_pbf_path: true });
      return;
    }
    if (clean.toLowerCase().endsWith(".pbf")) {
      dirtySettingsFieldsRef.current.add("sourceKind");
      persistSettings({ default_pbf_path: clean, preferred_source_kind: "pbf" });
    } else {
      reportStatus("Local extract path must end with .osm.pbf or .pbf to be saved.");
    }
  };

  const handleRemoveSavedPbf = (targetPath: string) => {
    if (applyingDelta) return;
    dirtySettingsFieldsRef.current.add("pbfPath");
    persistSettings({ remove_saved_pbf_path: targetPath });
    if (isSameLocalPath(pbfPath, targetPath, caseInsensitivePaths)) {
      setPbfPath("");
    }
  };

  const handleCheckPbfDelta = async () => {
    if (busy || applyingDelta || !effectivePbfPath) return;
    const targetPath = effectivePbfPath;
    const checkStartSettingsEpoch = settingsEpochRef.current;
    const seq = ++deltaCheckSeqRef.current;
    deltaCheckAbortRef.current?.abort();
    const ctrl = new AbortController();
    deltaCheckAbortRef.current = ctrl;
    setCheckingDelta(true);
    try {
      const res = await checkPbfDelta(targetPath, ctrl.signal);
      // P1-05: Discard stale completions if user switched PBF or started another check/apply!
      if (
        seq !== deltaCheckSeqRef.current ||
        ctrl.signal.aborted ||
        !isSameLocalPath(
          res.path,
          effectivePbfPathRef.current,
          caseInsensitivePathsRef.current
        )
      ) {
        return;
      }
      // P5-01, P6-01, P6-02 & P6-03: Validate late check completion against LIVE cached entries &
      // settings epoch; block stale freshness on any mismatch/recovery, fence earlier settings ops,
      // and reconcile authoritatively via refreshAppSettings()!
      const verdict = shouldAcceptDeltaCheckCompletion(
        res,
        savedPbfEntriesRef.current,
        caseInsensitivePathsRef.current,
        checkStartSettingsEpoch,
        settingsEpochRef.current
      );
      if (verdict.invalidateFreshness) {
        setLastBuildKey(null);
        setLastExportedScsKey(null);
        setScsValidation(null);
      }
      if (verdict.needsSettingsRefresh) {
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        void refreshAppSettings();
      }
      if (!verdict.accept) {
        return;
      }
      setDeltaCheckResult(res);
      const noun = formatReplicationCadence(res.cadence);
      if (!res.supported) {
        reportStatus(
          res.reason ?? "This custom .osm.pbf does not advertise upstream replication diffs."
        );
      } else if (res.recommend_full_refresh) {
        reportStatus(
          res.outdated_summary ??
            res.reason ??
            `${res.pending_diffs} ${noun} diffs behind — run Full Redownload instead.`
        );
      } else if (res.pending_diffs > 0) {
        reportStatus(
          `${res.outdated_summary ?? `${res.pending_diffs} ${noun} OSM diffs available`} (~${Math.max(1, res.est_download_mb)} MB vs ${formatBytes(res.base_bytes)} full file). Click Delta Update (.osc.gz) to apply.`
        );
      } else {
        reportStatus(
          res.outdated_summary ??
            "Local .osm.pbf is already up to date with upstream OSM replication."
        );
      }
    } catch (err) {
      if (seq !== deltaCheckSeqRef.current || ctrl.signal.aborted) return;
      reportStatus(`Diff check error: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      if (seq === deltaCheckSeqRef.current) {
        deltaCheckAbortRef.current = null;
        setCheckingDelta(false);
      }
    }
  };

  const handleApplyPbfDelta = () => {
    if (busy || applyingDelta || !effectivePbfPath) return;
    const targetPath = effectivePbfPath;
    const fname = targetPath.replace(/\\/g, "/").split("/").pop() ?? "local.osm.pbf";
    const opId = `delta_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
    // Cancel any stale check first so its result cannot race with apply (P1-05)
    deltaCheckSeqRef.current += 1;
    deltaCheckAbortRef.current?.abort();
    deltaCheckAbortRef.current = null;
    setCheckingDelta(false);

    if (pbfDeltaCancelTimerRef.current !== null) {
      window.clearTimeout(pbfDeltaCancelTimerRef.current);
      pbfDeltaCancelTimerRef.current = null;
    }
    pbfDeltaAbortRef.current?.abort();
    const controller = new AbortController();
    pbfDeltaAbortRef.current = controller;
    activeDeltaOpRef.current = { opId, path: targetPath, filename: fname };
    lastLoggedProgressKeyRef.current = null;
    lastLoggedCompletedKeyRef.current = null;
    setApplyingDelta(true);
    setBusy(true);
    setBusyLabel(`Applying incremental OSM diffs (.osc.gz) to ${fname}...`);
    applyPbfDelta(targetPath, opId, controller.signal)
      .then((res) => {
        if (pbfDeltaAbortRef.current !== controller) return;
        setDeltaCheckResult(res.status);
        if (res.applied_now > 0) {
          // P1-04: Invalidate previous build & export freshness whenever the active PBF overlay advances!
          setLastBuildKey(null);
          setLastExportedScsKey(null);
          setScsValidation(null);
          const noun = formatReplicationCadence(res.status.cadence);
          reportStatus(
            `Incremental delta updated ${fname}: +${res.applied_now} ${noun} diff${res.applied_now === 1 ? "" : "s"} (${formatBytes(res.downloaded_bytes)} downloaded · ${res.updated_nodes.toLocaleString()} nodes, ${res.updated_ways.toLocaleString()} ways, ${res.deleted_elements.toLocaleString()} removals; base .osm.pbf untouched).`
          );
        } else {
          reportStatus(`${fname} is already up to date (0 pending diffs).`);
        }
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        void refreshAppSettings();
      })
      .catch((err) => {
        if (pbfDeltaAbortRef.current === controller) {
          // P3-04: Commit status may be uncertain (e.g. post-rename fsync error or late abort) —
          // clear stale delta check & invalidate build/export freshness so stale exports stay blocked!
          deltaCheckSeqRef.current += 1;
          deltaCheckAbortRef.current?.abort();
          deltaCheckAbortRef.current = null;
          setCheckingDelta(false);
          setDeltaCheckResult(null);
          setLastBuildKey(null);
          setLastExportedScsKey(null);
          setScsValidation(null);
          if (controller.signal.aborted) {
            reportStatus("Incremental delta update aborted.");
          } else {
            reportStatus(err instanceof Error ? err.message : String(err));
          }
        }
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        void refreshAppSettings();
      })
      .finally(() => {
        if (pbfDeltaAbortRef.current === controller) {
          if (pbfDeltaCancelTimerRef.current !== null) {
            window.clearTimeout(pbfDeltaCancelTimerRef.current);
            pbfDeltaCancelTimerRef.current = null;
          }
          pbfDeltaAbortRef.current = null;
          activeDeltaOpRef.current = null;
          lastLoggedProgressKeyRef.current = null;
          lastLoggedCompletedKeyRef.current = null;
          setApplyingDelta(false);
          setBusy(false);
          setProgress((prev) =>
            prev?.project_id?.startsWith("pbf_delta") ? null : prev
          );
        }
      });
  };

  const handleCancelPbfDelta = () => {
    // P1-06: Always cancel the exact immutable opId + target path captured when Apply started!
    const activeOp = activeDeltaOpRef.current;
    const activeCtrl = pbfDeltaAbortRef.current;
    if (!activeOp) return;
    setBusyLabel(`Stopping incremental delta update for ${activeOp.filename}...`);
    void cancelPbfDelta({ opId: activeOp.opId, path: activeOp.path })
      .then(() => {
        if (activeCtrl && pbfDeltaAbortRef.current === activeCtrl) {
          if (pbfDeltaCancelTimerRef.current !== null) {
            window.clearTimeout(pbfDeltaCancelTimerRef.current);
          }
          pbfDeltaCancelTimerRef.current = window.setTimeout(() => {
            if (pbfDeltaAbortRef.current === activeCtrl) {
              activeCtrl.abort();
            }
          }, 8_000);
        }
      })
      .catch((err) => {
        reportStatus(`Delta cancel error: ${err instanceof Error ? err.message : String(err)}`);
      });
  };

  const handleResetPbfDelta = async () => {
    if (busy || applyingDelta || !effectivePbfPath) return;
    const targetPath = effectivePbfPath;
    deltaCheckSeqRef.current += 1;
    deltaCheckAbortRef.current?.abort();
    deltaCheckAbortRef.current = null;
    setCheckingDelta(false);
    try {
      const ev = await deletePbfDelta(targetPath);
      setDeltaCheckResult(null);
      // P1-04: Invalidate previous build & export freshness when resetting the active PBF delta overlay!
      setLastBuildKey(null);
      setLastExportedScsKey(null);
      setScsValidation(null);
      reportStatus(ev.message);
      minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
      void refreshAppSettings();
    } catch (err) {
      // P4-02: Reset may have already unlinked/deactivated the overlay before encountering an error —
      // conservatively clear stale delta check & build/export freshness and refresh settings!
      deltaCheckSeqRef.current += 1;
      (deltaCheckAbortRef.current as AbortController | null)?.abort();
      deltaCheckAbortRef.current = null;
      setCheckingDelta(false);
      setDeltaCheckResult(null);
      setLastBuildKey(null);
      setLastExportedScsKey(null);
      setScsValidation(null);
      reportStatus(`Reset delta error: ${err instanceof Error ? err.message : String(err)}`);
      minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
      void refreshAppSettings();
    }
  };

  const handleCopyPbfUrl = async (url: string, label: string) => {
    if (navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(url);
        reportStatus(`Copied direct ${label} .osm.pbf URL (ready for IDM / FDM).`);
      } catch {
        reportStatus(`Direct URL: ${url}`);
      }
    } else {
      reportStatus(`Direct URL: ${url}`);
    }
  };

  const handleDiscardPartialPbf = async (extract: PbfCatalogEntry) => {
    try {
      const ev = await discardGeofabrikPartial(extract.key);
      reportStatus(ev.message);
      void refreshPbfCatalog();
    } catch (err) {
      reportStatus(`Discard partial error: ${String(err)}`);
    }
  };

  const handleDownloadGeofabrik = (
    targetExtract?: PbfCatalogEntry | null,
    forceRefresh = false
  ) => {
    const extract = targetExtract ?? recommendedPbfExtract;
    const key = extract?.key ?? selectedPlace.countryCode;
    const label = extract?.label ?? selectedPlace.countryCode ?? "Region";
    if (!key) return;

    const hasPartial = Boolean(extract?.partial_bytes && extract.partial_bytes > 0);
    // Guard accidental clicks on huge 10+ GB extracts (Europe 31 GB / Planet 90 GB) unless resuming an already-started download
    if (
      extract &&
      extract.approx_mb >= 10_000 &&
      !hasPartial &&
      confirmLargePbfKey !== extract.key
    ) {
      setConfirmLargePbfKey(extract.key);
      const sizeStr = formatBytes(extract.approx_mb * 1024 * 1024);
      reportStatus(
        `${extract.label} latest .osm.pbf is ~${sizeStr}. Click "Confirm" to start, or pick a smaller sub-region on Geofabrik.de.`
      );
      return;
    }

    setConfirmLargePbfKey(null);
    dirtySettingsFieldsRef.current.add("pbfPath");
    dirtySettingsFieldsRef.current.add("sourceKind");
    if (pbfCancelFallbackTimerRef.current !== null) {
      window.clearTimeout(pbfCancelFallbackTimerRef.current);
      pbfCancelFallbackTimerRef.current = null;
    }
    pbfDownloadAbortRef.current?.abort();
    const controller = new AbortController();
    pbfDownloadAbortRef.current = controller;
    downloadingPbfKeyRef.current = key;
    lastLoggedProgressKeyRef.current = null;
    lastLoggedCompletedKeyRef.current = null;
    setDownloadingPbfKey(key);
    setBusy(true);
    const streamLabel =
      pbfStreams > 0
        ? `${pbfStreams} streams`
        : `Auto (${extract?.recommended_streams ?? 8} streams)`;
    setBusyLabel(
      hasPartial
        ? `Resuming ${label} .osm.pbf (${streamLabel})...`
        : `Fetching latest ${label} .osm.pbf (${streamLabel})...`
    );
    downloadGeofabrikPbf(
      key,
      forceRefresh,
      controller.signal,
      pbfStreams > 0 ? pbfStreams : null
    )
      .then((r) => {
        if (pbfDownloadAbortRef.current !== controller) return;
        dirtySettingsFieldsRef.current.add("pbfPath");
        dirtySettingsFieldsRef.current.add("sourceKind");
        // P1-05: Always abort in-flight delta checks and clear stale check/build/export state on
        // same-path full redownload so refreshed base snapshots never inherit old delta freshness!
        deltaCheckSeqRef.current += 1;
        deltaCheckAbortRef.current?.abort();
        deltaCheckAbortRef.current = null;
        setCheckingDelta(false);
        setDeltaCheckResult(null);
        if (!r.cached) {
          setLastBuildKey(null);
          setLastExportedScsKey(null);
          setScsValidation(null);
        }
        setPbfPath(r.path);
        setSourceKind("pbf");
        setOfflineDemo(false);
        const freshness = r.cached
          ? r.verified_online === false
            ? "cached offline — freshness check unreachable"
            : "already up to date"
          : r.resumed_bytes && r.resumed_bytes > 0
            ? `resumed + finished (${r.streams_used ?? 1} streams)`
            : `downloaded latest (${r.streams_used ?? 1} streams)`;
        const dateNote = r.last_modified ? ` · ${r.last_modified}` : "";
        reportStatus(
          `${r.label} .osm.pbf ready (${formatBytes(r.bytes)}, ${freshness}${dateNote})`
        );
        void refreshPbfCatalog();
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        void refreshAppSettings();
        void refreshAtlas19(gameTarget);
      })
      .catch((err) => {
        if (pbfDownloadAbortRef.current === controller) {
          // P7-02: Download outcome on disk may be uncertain (e.g. same-path replacement finished
          // just before connection/response error) -> invalidate freshness & delta state conservatively!
          deltaCheckSeqRef.current += 1;
          deltaCheckAbortRef.current?.abort();
          deltaCheckAbortRef.current = null;
          setCheckingDelta(false);
          setDeltaCheckResult(null);
          setLastBuildKey(null);
          setLastExportedScsKey(null);
          setScsValidation(null);
          if (controller.signal.aborted) {
            reportStatus("Download connection aborted locally.");
          } else {
            const msg = err instanceof Error ? err.message : String(err);
            reportStatus(msg);
          }
        }
        void refreshPbfCatalog();
        minAuthoritativeSettingsOpSeqRef.current = settingsOpSeqRef.current;
        void refreshAppSettings();
        void refreshAtlas19(gameTarget);
      })
      .finally(() => {
        if (pbfDownloadAbortRef.current === controller) {
          if (pbfCancelFallbackTimerRef.current !== null) {
            window.clearTimeout(pbfCancelFallbackTimerRef.current);
            pbfCancelFallbackTimerRef.current = null;
          }
          pbfDownloadAbortRef.current = null;
          downloadingPbfKeyRef.current = null;
          lastLoggedProgressKeyRef.current = null;
          lastLoggedCompletedKeyRef.current = null;
          setDownloadingPbfKey(null);
          setBusy(false);
          setProgress((prev) =>
            prev?.project_id?.startsWith("pbf_download") ? null : prev
          );
        }
      });
  };

  const handleCancelGeofabrik = () => {
    const activeKey = downloadingPbfKeyRef.current ?? downloadingPbfKey;
    const activeCtrl = pbfDownloadAbortRef.current;
    setBusyLabel("Stopping .osm.pbf download...");
    void cancelGeofabrikDownload(activeKey ?? undefined)
      .then((ev) => {
        const count =
          typeof ev.data?.cancelled_count === "number" ? ev.data.cancelled_count : 0;
        if (count === 0) {
          reportStatus(ev.message || "No active .osm.pbf download to cancel.");
          return;
        }
        // Let the original download request flush its checkpoint and return the authoritative
        // backend status (saved for resume vs. non-resumable vs. checkpoint error) (P2-2).
        // Only abort locally after a 10s fallback if the connection itself stalls.
        if (activeCtrl && pbfDownloadAbortRef.current === activeCtrl) {
          if (pbfCancelFallbackTimerRef.current !== null) {
            window.clearTimeout(pbfCancelFallbackTimerRef.current);
          }
          pbfCancelFallbackTimerRef.current = window.setTimeout(() => {
            if (pbfDownloadAbortRef.current === activeCtrl) {
              activeCtrl.abort();
            }
          }, 10_000);
        }
      })
      .catch((err) => {
        reportStatus(`Cancel request error: ${err instanceof Error ? err.message : String(err)}`);
      });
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

  const handleFocusCatalogRegion = (reg: Atlas19CatalogItem) => {
    const place: AtlasPlace = {
      id: `atlas19_${reg.slug}`,
      name: reg.name,
      parent: reg.continent,
      scope: "region",
      countryCode: reg.country_codes[0],
      areaKm2: Math.round(reg.est_sectors_19 * 76 * 76),
      recommendedScale: "OneToNineteen",
      bbox: reg.bbox,
      center: reg.center,
    };
    // P0-02 & P2-06: Route through selectPlace to clear openedProjectId, pending boundary/route/homePin,
    // and stale export state, then apply the exact catalog transition (clearing PBF if uncached!).
    selectPlace(place, false, false, false);
    const next = computeCatalogRegionFocusTransition(reg, MAX_SECTOR_BUDGET);
    setScale(next.scale);
    setMaxTiles(next.maxTiles);
    setFullCoverageMode(next.fullCoverageMode);
    setActiveCatalogSlug(next.activeCatalogSlug);
    setActiveCatalogPbfKey(reg.pbf_key);
    setActiveCatalogName(reg.name);
    dirtySettingsFieldsRef.current.add("pbfPath");
    dirtySettingsFieldsRef.current.add("sourceKind");
    setPbfPath(next.pbfPath);
    setSourceKind(next.sourceKind);
    setOfflineDemo(next.offlineDemo);
    setInspectorTab("build");
    setRightHudOpen(true);
    setViewMode("2d");
    reportStatus(
      `Loaded 1:19 Global Atlas region p${reg.part_tag} (${reg.name}) at full 1:19 scale${reg.pbf_cached ? " with cached PBF" : ` (recommended PBF: ${reg.pbf_key})`}. Build World, then click Add to 1:19 Global Atlas.`
    );
  };

  const handleOpenAtlas19FromBanner = async () => {
    setLeftHudOpen(true);
    setLeftTab("global19");
    // P2-05: Always route through the sequenced, abort-safe `refreshAtlas19` and discard stale clicks
    // or cross-game switches before applying the resolved quick intent!
    const snapGame = gameTargetRef.current;
    const snapPlace = {
      name: selectedPlace.name,
      scope: selectedPlace.scope,
      countryCode: selectedPlace.countryCode,
      parent: selectedPlace.parent,
      bbox: selectedPlace.bbox,
    };
    const intentSeq = ++atlas19BannerIntentSeqRef.current;
    const refreshRes = await refreshAtlas19(snapGame);
    // P2-03: Discard superseded or aborted refreshes (NEVER fall back to stale captured catalog!)
    if (
      refreshRes.superseded ||
      intentSeq !== atlas19BannerIntentSeqRef.current ||
      gameTargetRef.current !== snapGame
    ) {
      return;
    }
    const cat = refreshRes.status?.catalog ?? [];
    const intent = resolveAtlas19QuickIntent({
      placeName: snapPlace.name,
      placeScope: snapPlace.scope,
      countryCode: snapPlace.countryCode,
      parent: snapPlace.parent,
      placeBbox: snapPlace.bbox,
      catalog: cat,
    });
    setAtlas19ContinentFilterByGame((prev) => ({
      ...prev,
      [snapGame]: intent.continentFilter,
    }));
    setAtlas19SelectedByGame((prev) => ({
      ...prev,
      [snapGame]: intent.selectedSlugs,
    }));
    setAtlas19PulseNonce((n) => n + 1);
    const hasPlanet =
      pbfCatalog.some((e) => e.key === "EARTH" && Boolean(e.local_path)) ||
      cat.some((c) => c.pbf_source_key === "EARTH");
    const msg =
      intent.selectedSlugs.length > 0
        ? `Opened 1:19 Multi-Part Builder for ${intent.summaryLabel}${
            hasPlanet ? " (cached Planet Earth .osm.pbf ready)" : ""
          }. Click "Build & Export" on the left to start automatically.`
        : "Opened 1:19 Multi-Part Builder. Check one or more regional packs below to build at full 1:19 scale.";
    setAtlas19Outcome("ok");
    setAtlas19Message(msg);
    reportStatus(msg);
  };

  const handleStopAtlas19BatchAfterCurrent = () => {
    atlas19StopAfterRef.current = true;
    setAtlas19Batch((prev) => (prev ? { ...prev, stopAfterCurrent: true } : prev));
    reportStatus("Will stop 1:19 batch cleanly after the current part finishes & rebuild shared Core.");
  };

  const handleCancelAtlas19BatchNow = () => {
    void handleCancelBuild();
  };

  const handleRebuildAtlas19Core = async () => {
    if (busy) return;
    setBusy(true);
    setBusyLabel("Rebuilding shared wf_earth19 Core...");
    setAtlas19Validation(null);
    try {
      const ev = await rebuildAtlas19Core(gameTarget);
      setAtlas19Outcome(ev.status === "ok" ? "ok" : "error");
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
      await refreshAtlas19(gameTarget);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`1:19 Core rebuild error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRunAtlas19Batch = async (
    regions: Atlas19CatalogItem[],
    autoInstall: boolean
  ) => {
    if (busy || regions.length === 0) return;
    const ready = regions.filter((r) => r.pbf_cached && Boolean(r.pbf_local_path));
    if (ready.length === 0) {
      const missingKeys = [...new Set(regions.map((r) => r.pbf_key))].join(", ");
      const msg = `Download a local .osm.pbf extract first (${missingKeys} or Planet Earth) before starting a 1:19 batch build.`;
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(msg);
      return;
    }

    const batchGame = gameTarget;
    atlas19BatchRunningRef.current = true;
    atlas19StopAfterRef.current = false;
    atlas19CancelNowRef.current = false;
    setBusy(true);
    setAtlas19Validation(null);
    setAtlas19Outcome(null);
    setAtlas19Message(null);

    let completed = 0;
    let failed = 0;
    let coreRebuiltOnLast = false;
    let exportAttempted = false;
    const errors: string[] = [];

    try {
      for (let i = 0; i < ready.length; i++) {
        if (atlas19CancelNowRef.current || (i > 0 && atlas19StopAfterRef.current)) {
          break;
        }
        const reg = ready[i];
        const isLast = i === ready.length - 1 && !atlas19StopAfterRef.current;
        // P1-09: Dedicated batch project namespace prevents overwriting manual custom builds!
        const pid = atlas19BatchProjectId(reg.slug);
        const requiredTiles = computeAtlas19BatchTileBudget(reg, MAX_SECTOR_BUDGET);
        activeBuildProjectIdRef.current = pid;
        setActiveBuildProjectId(pid);
        setBusyLabel(`1:19 Batch (${i + 1}/${ready.length}): Building ${reg.name}...`);
        setAtlas19Batch({
          running: true,
          phase: "building",
          total: ready.length,
          currentIndex: i,
          currentLabel: reg.name,
          currentTag: reg.part_tag,
          currentStage: `Building ${requiredTiles.toLocaleString()} full 1:19 sectors from local PBF...`,
          completed,
          failed,
          stopAfterCurrent: atlas19StopAfterRef.current,
        });
        setProgress({
          type: "progress",
          project_id: pid,
          stage: "osm",
          pct: 2,
          message: `1:19 Batch (${i + 1}/${ready.length}): Streaming PBF for ${reg.name}...`,
        });

        try {
          // P2-02: Invalidate active-project freshness & consent state BEFORE starting a matching
          // batch rebuild so a failure after IR publication can never leave stale freshness live!
          if (builtProjectId === pid || openedProjectId === pid) {
            setLastBuildKey(null);
            setLastExportedScsKey(null);
            setScsValidation(null);
            setAttribution([]);
            setHasNc(false);
          }
          const buildRes = await buildProject(pid, {
            origin_lat: reg.center[0],
            origin_lon: reg.center[1],
            scale: "OneToNineteen",
            preset,
            include_non_commercial: includeSatelliteAerial,
            offline_demo: false,
            selection_name: reg.name,
            selection_scope: "region",
            bbox: reg.bbox,
            max_tiles: requiredTiles,
            pbf_path: reg.pbf_local_path ?? undefined,
            clip_to_boundary: false,
          });
          if (builtProjectId === pid || openedProjectId === pid) {
            setBuiltTiles(buildRes.tiles);
            setLastBuildKey(null);
            setLastExportedScsKey(null);
            setScsValidation(null);
            setAttribution(buildRes.attribution);
            setHasNc(buildRes.has_non_commercial);
            setGlbVersion(Date.now());
          }
          // P1-01: Refuse silent partial geographic coverage!
          if (buildRes.tiles.length < buildRes.total_estimated_tiles) {
            throw new Error(
              `Partial geographic coverage (${buildRes.tiles.length}/${buildRes.total_estimated_tiles} sectors) — refusing to mark pack complete`
            );
          }
          if (atlas19CancelNowRef.current) break;

          // Clear build cancel ID before entering atomic export phase (P2-02)
          activeBuildProjectIdRef.current = null;
          setActiveBuildProjectId(null);
          setBusyLabel(`1:19 Batch (${i + 1}/${ready.length}): Exporting part p${reg.part_tag}...`);
          setAtlas19Batch((prev) =>
            prev
              ? {
                  ...prev,
                  phase: "exporting",
                  currentStage: `Exporting ${batchGame.toUpperCase()} part p${reg.part_tag}...`,
                }
              : prev
          );
          const shouldRebuildCore = isLast || atlas19StopAfterRef.current;
          exportAttempted = true;
          const ev = await exportAtlas19Part({
            project_id: pid,
            game_target: batchGame,
            catalog_slug: reg.slug,
            display_title: reg.name,
            dlc_mode: dlcMode,
            perf_tier: perfTier,
            building_budget: buildingBudget,
            rebuild_core: shouldRebuildCore,
          });
          if (ev.status !== "ok") {
            throw new Error(ev.message || `Export failed for ${reg.name}`);
          }
          completed++;
          coreRebuiltOnLast = shouldRebuildCore;
          reportStatus(`1:19 Batch (${completed}/${ready.length}): Exported p${reg.part_tag} ${reg.name}`);
          await refreshAtlas19(batchGame);
          void refreshProjects();
        } catch (err) {
          failed++;
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(`p${reg.part_tag} ${reg.name}: ${msg}`);
          reportStatus(`1:19 Batch part p${reg.part_tag} error: ${msg}`);
          void refreshProjects();
          if (atlas19CancelNowRef.current) break;
        } finally {
          activeBuildProjectIdRef.current = null;
          setActiveBuildProjectId(null);
        }
      }

      // P2-02: Query authoritative un-abortable Core status directly so concurrent UI refreshes
      // cannot supersede verification and cause false Core-ready claims!
      const fetchAuthoritativeBatchStatus = async (): Promise<Atlas19StatusResponse | null> => {
        try {
          const authoritative = await getAtlas19Status(batchGame);
          if (gameTargetRef.current === batchGame) {
            setAtlas19Status(authoritative);
          }
          return authoritative;
        } catch {
          return null;
        }
      };

      let postStatus = await fetchAuthoritativeBatchStatus();
      const needsCoreRecovery =
        (completed > 0 && !coreRebuiltOnLast) ||
        (exportAttempted && (postStatus === null || Boolean(postStatus.summary.core_needs_rebuild)));
      let coreConfirmedFresh = Boolean(
        postStatus?.summary.core_ready && !postStatus.summary.core_needs_rebuild
      );

      if (needsCoreRecovery) {
        setBusyLabel("Rebuilding shared wf_earth19 Core...");
        setAtlas19Batch((prev) =>
          prev
            ? {
                ...prev,
                phase: "rebuilding_core",
                currentStage: "Rebuilding shared wf_earth19 Core...",
              }
            : prev
        );
        try {
          await rebuildAtlas19Core(batchGame);
          postStatus = await fetchAuthoritativeBatchStatus();
          coreConfirmedFresh = Boolean(
            postStatus?.summary.core_ready && !postStatus.summary.core_needs_rebuild
          );
        } catch (err) {
          coreConfirmedFresh = false;
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(`Core rebuild: ${msg}`);
        }
      }

      // P1-05 & P2-02: Pass FULL `regions.length` (never `ready.length`) so skipped unavailable packs
      // strictly block auto-install, and require confirmed fresh Core before reporting success!
      const completionEval = evaluateAtlas19BatchCompletion({
        autoInstall,
        requestedCount: regions.length,
        readyCount: ready.length,
        completed,
        failed,
        cancelled: atlas19CancelNowRef.current,
        stoppedEarly: atlas19StopAfterRef.current && completed < ready.length,
        coreConfirmedFresh,
      });
      if (completionEval.coreUnconfirmedError) {
        errors.push(completionEval.coreUnconfirmedError);
      }

      if (completionEval.allowAutoInstall) {
        setBusyLabel(`Installing 1:19 Atlas combo to ${batchGame.toUpperCase()}...`);
        setAtlas19Batch((prev) =>
          prev
            ? {
                ...prev,
                phase: "installing",
                currentStage: `Installing to ${batchGame.toUpperCase()} + Career Profile...`,
              }
            : prev
        );
        try {
          const instEv = await installAtlas19Ets2(batchGame, true);
          reportStatus(instEv.message);
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          errors.push(`Install: ${msg}`);
        }
      }

      await fetchAuthoritativeBatchStatus();
      const stoppedEarly =
        atlas19CancelNowRef.current || (atlas19StopAfterRef.current && completed < ready.length);
      const finalSummary = formatAtlas19BatchCompletionMessage({
        gameTarget: batchGame,
        requestedCount: regions.length,
        completed,
        failed,
        skippedUnavailable: completionEval.skippedUnavailable,
        stoppedEarly,
        allowAutoInstall: completionEval.allowAutoInstall,
        coreConfirmedFresh,
        errors,
      });
      setAtlas19Outcome(finalSummary.outcome);
      setAtlas19Message(finalSummary.message);
      reportStatus(finalSummary.message);
    } finally {
      atlas19BatchRunningRef.current = false;
      setAtlas19Batch(null);
      setProgress(null);
      setBusy(false);
    }
  };

  const handleAddBuiltToAtlas19 = async (
    catalogSlug?: string | null,
    displayTitle?: string | null
  ) => {
    if (busy || !builtProjectId || !hasFreshBuild) return;
    setBusy(true);
    setBusyLabel(`Exporting 1:19 Global Atlas part (${displayTitle || selectedPlace.name})...`);
    setAtlas19Message(null);
    setAtlas19Validation(null);
    setAtlas19Outcome(null);
    try {
      const ev = await exportAtlas19Part({
        project_id: builtProjectId,
        game_target: gameTarget,
        catalog_slug: catalogSlug ?? activeCatalogSlug ?? null,
        display_title: displayTitle ?? selectedPlace.name,
        dlc_mode: dlcMode,
        perf_tier: perfTier,
        building_budget: buildingBudget,
        rebuild_core: true,
      });
      setAtlas19Outcome(ev.status === "ok" ? "ok" : "error");
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
      await refreshAtlas19(gameTarget);
      setLeftTab("global19");
      setLeftHudOpen(true);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`1:19 Atlas export error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleToggleAtlas19Part = async (partTag: string, enabled: boolean) => {
    if (busy) return;
    setBusy(true);
    setBusyLabel(`${enabled ? "Enabling" : "Disabling"} 1:19 part p${partTag}...`);
    setAtlas19Validation(null);
    try {
      const ev = await toggleAtlas19Part(partTag, enabled, gameTarget);
      setAtlas19Outcome(ev.status === "ok" ? "ok" : "error");
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
      await refreshAtlas19(gameTarget);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`1:19 Atlas toggle error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveAtlas19Part = async (partTag: string) => {
    if (busy) return;
    setBusy(true);
    setBusyLabel(`Removing 1:19 part p${partTag}...`);
    setAtlas19Validation(null);
    try {
      const ev = await removeAtlas19Part(partTag, gameTarget);
      setAtlas19Outcome(ev.status === "ok" ? "ok" : "error");
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
      await refreshAtlas19(gameTarget);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`1:19 Atlas remove error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleVerifyAtlas19Combo = async () => {
    if (busy) return;
    setBusy(true);
    setBusyLabel("Verifying 1:19 Global Atlas combo (0 collisions check)...");
    try {
      const ev = await verifyAtlas19Combo(gameTarget);
      const parsed = extractPluginValidation(ev.data);
      setAtlas19Validation(parsed);
      setAtlas19Outcome(
        ev.status === "ok" && parsed?.certification_status !== "failed" ? "ok" : "error"
      );
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Validation(null);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`Combo verify error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleInstallAtlas19Combo = async () => {
    if (busy) return;
    setBusy(true);
    setBusyLabel(`Installing 1:19 Global Atlas + Career Profile (${gameTarget.toUpperCase()})...`);
    try {
      const ev = await installAtlas19Ets2(gameTarget, true);
      setAtlas19Outcome(ev.status === "ok" ? "ok" : "error");
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`Atlas install error: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleValidateAtlas19Editor = async () => {
    if (busy) return;
    setBusy(true);
    setBusyLabel(`Validating 1:19 Global Atlas in ${gameTarget.toUpperCase()} Map Editor...`);
    try {
      const ev = await validateAtlas19Editor(gameTarget);
      const parsed = extractPluginValidation(ev.data);
      setAtlas19Validation(parsed);
      setAtlas19Outcome(
        ev.status === "ok" && parsed?.certification_status !== "failed" ? "ok" : "error"
      );
      setAtlas19Message(ev.message);
      reportStatus(ev.message);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAtlas19Validation(null);
      setAtlas19Outcome("error");
      setAtlas19Message(msg);
      reportStatus(`Atlas editor validation error: ${msg}`);
    } finally {
      setBusy(false);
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
            <button
              type="button"
              className="brand-tag brand-tag-btn"
              onClick={() => void handleCheckAppUpdate(true)}
              disabled={checkingUpdate}
              title="Click to check for WorldForge Studio updates (in-place upgrade — no uninstall needed)"
            >
              {checkingUpdate ? "Checking..." : "v0.18.0"}
            </button>
            {appUpdate?.update_available && appUpdate.latest_version && (
              <button
                type="button"
                className="update-pill"
                onClick={() => setUpdatePanelOpen((v) => !v)}
                title={`WorldForge Studio v${appUpdate.latest_version} is available (1-click in-place update)`}
              >
                <DownloadSimple size={12} weight="bold" />
                Update v{appUpdate.latest_version}
              </button>
            )}
          </div>
        </div>

        {updatePanelOpen && appUpdate?.update_available && appUpdate.latest_version && (
          <div className="update-popover" role="dialog" aria-label="WorldForge Studio Update">
            <div className="update-popover-head">
              <span>WorldForge Studio v{appUpdate.latest_version} available</span>
              <button
                type="button"
                className="hud-close-btn"
                onClick={() => setUpdatePanelOpen(false)}
                aria-label="Close update notice"
              >
                <X size={13} />
              </button>
            </div>
            <p className="pbf-guide-text">
              Upgrades <strong>in-place</strong> right over v{appUpdate.current_version} (no uninstall needed). All saved projects and downloaded <code className="mono">.osm.pbf</code> files stay untouched.
            </p>
            <div className="pbf-guide-actions">
              {appUpdate.in_place_supported && appUpdate.has_sha256 && (
                <button
                  type="button"
                  className="btn primary compact btn-wrap"
                  disabled={busy || updatingApp}
                  onClick={() => void handleInstallAppUpdate()}
                >
                  {updatingApp ? (
                    <SpinnerGap size={13} className="spin" />
                  ) : (
                    <DownloadSimple size={13} weight="bold" />
                  )}
                  {updatingApp
                    ? "Downloading & Verifying..."
                    : `1-Click Update (${appUpdate.asset_bytes ? formatBytes(appUpdate.asset_bytes) : "Installer"})`}
                </button>
              )}
              <a
                href={appUpdate.release_url}
                target="_blank"
                rel="noopener noreferrer"
                className="btn secondary compact"
                style={{ textDecoration: "none" }}
              >
                Release Notes <ArrowSquareOut size={12} />
              </a>
            </div>
          </div>
        )}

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
            onClick={() => {
              dirtySettingsFieldsRef.current.add("theme");
              const nextTheme = theme === "dark" ? "light" : "dark";
              setTheme(nextTheme);
              persistSettings({ theme: nextTheme });
            }}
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
            maxTiles={effectiveMaxTiles}
            geojson={selectedPlace.geojson}
            sectorFeatures={gridStats.features}
            routePoints={activeRoute?.points ?? null}
            theme={theme}
            leftHudOpen={leftHudOpen}
            rightHudOpen={rightHudOpen}
            onMapClick={handleMapClick}
            onSelectCountry={handleSelectCountry}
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
              {leftTab === "atlas"
                ? "World Atlas"
                : leftTab === "global19"
                  ? "1:19 Global Atlas"
                  : "Saved Projects"}
            </span>
            <span className="hud-count">
              {leftTab === "atlas"
                ? visiblePlaces.length
                : leftTab === "global19"
                  ? projectAtlas19PanelView(atlas19Status, gameTarget).navBuiltCount
                  : savedProjects.length}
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
          <div className="segmented-track cols-3" role="tablist" aria-label="Explorer section">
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
              aria-selected={leftTab === "global19"}
              className={`segmented-btn ${leftTab === "global19" ? "active-accent" : ""}`}
              onClick={() => {
                setLeftTab("global19");
                void refreshAtlas19(gameTarget);
              }}
              title="Multi-Part 1:19 Full-Quality Global Atlas (zero shrinking across all 6 continents)"
            >
              1:19 Earth{(() => {
                const { navBuiltCount } = projectAtlas19PanelView(atlas19Status, gameTarget);
                return navBuiltCount > 0 ? ` (${navBuiltCount})` : "";
              })()}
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

          {leftTab === "global19" ? (
            <GlobalAtlas19Panel
              status={atlas19Status}
              loading={loadingAtlas19}
              busy={busy}
              gameTarget={gameTarget}
              builtProjectId={builtProjectId}
              builtProjectName={selectedPlace.name}
              builtProjectScale={hasFreshBuild ? scale : null}
              hasFreshBuild={hasFreshBuild}
              downloadingPbfKey={downloadingPbfKey}
              planetPbfCached={
                pbfCatalog.some((e) => e.key === "EARTH" && Boolean(e.local_path)) ||
                Boolean(atlas19Status?.catalog.some((c) => c.pbf_source_key === "EARTH"))
              }
              comboValidation={atlas19Validation}
              comboMessage={atlas19Message}
              comboOutcome={atlas19Outcome}
              continentFilter={atlas19ContinentFilterByGame[gameTarget]}
              selectedSlugs={atlas19SelectedByGame[gameTarget]}
              autoInstallAfterBatch={atlas19AutoInstallByGame[gameTarget]}
              pulseNonce={atlas19PulseNonce}
              lastConsumedPulseNonce={atlas19ConsumedPulseNonce}
              batchState={atlas19Batch}
              onChangeContinentFilter={(cont) =>
                setAtlas19ContinentFilterByGame((prev) => ({ ...prev, [gameTarget]: cont }))
              }
              onChangeSelectedSlugs={(slugs) =>
                setAtlas19SelectedByGame((prev) => ({ ...prev, [gameTarget]: slugs }))
              }
              onChangeAutoInstall={(en) => {
                dirtySettingsFieldsRef.current.add("atlas19AutoInstall");
                setAtlas19AutoInstallByGame((prev) => ({ ...prev, [gameTarget]: en }));
                persistSettings({ atlas19_auto_install_by_game: { [gameTarget]: en } });
              }}
              onConsumePulseNonce={setAtlas19ConsumedPulseNonce}
              onRefresh={() => void refreshAtlas19(gameTarget)}
              onAddCurrentProject={(slug, title) => void handleAddBuiltToAtlas19(slug, title)}
              onFocusCatalogRegion={handleFocusCatalogRegion}
              onBuildSingleRegion={(reg) => void handleRunAtlas19Batch([reg], false)}
              onRunBatch={(regs, autoInst) => void handleRunAtlas19Batch(regs, autoInst)}
              onStopBatchAfterCurrent={handleStopAtlas19BatchAfterCurrent}
              onCancelBatchNow={handleCancelAtlas19BatchNow}
              onRebuildCore={() => void handleRebuildAtlas19Core()}
              onDownloadRegionPbf={(key) => {
                const entry = pbfCatalog.find((e) => e.key === key);
                if (entry) handleDownloadGeofabrik(entry, false);
              }}
              onTogglePart={(tag, en) => void handleToggleAtlas19Part(tag, en)}
              onRemovePart={(tag) => void handleRemoveAtlas19Part(tag)}
              onVerifyCombo={() => void handleVerifyAtlas19Combo()}
              onInstallCombo={() => void handleInstallAtlas19Combo()}
              onValidateEditor={() => void handleValidateAtlas19Editor()}
            />
          ) : leftTab === "atlas" ? (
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
              <div
                className="telemetry-metric"
                title={`Estimated exported ${activeExporterLabel} mod archive size based on ${plannedSectors.toLocaleString()} sectors, ${formatScale(scale)} scale, and ${preset} detail`}
              >
                <span className="metric-label">Est. Mod ({activeExporterLabel})</span>
                <span
                  className={`metric-value ${outputSizeEstimate.storageTier === "heavy" || outputSizeEstimate.storageTier === "massive" ? "size-warn" : ""}`}
                >
                  {formatByteRange(
                    outputSizeEstimate.exportMinBytes,
                    outputSizeEstimate.exportMaxBytes
                  )}
                </span>
              </div>
              <div
                className="telemetry-metric"
                title="Estimated compiled project cache (elevation rasters + vector tiles) on disk"
              >
                <span className="metric-label">Est. Build Cache</span>
                <span className="metric-value">
                  {formatByteRange(
                    outputSizeEstimate.irMinBytes,
                    outputSizeEstimate.irMaxBytes
                  )}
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
                  <span className="field-hint">ETS2 / ATS Standard</span>
                </div>
                <div className="scale-locked-card" aria-label="Map scale locked to 1:19">
                  <div className="scale-locked-main">
                    <span className="scale-locked-ratio">{formatScale(scale)}</span>
                    <span className="scale-locked-desc">
                      {scale === "OneToNineteen"
                        ? "Real-World Truck Sim Scale"
                        : "Legacy Saved Project"}
                    </span>
                  </div>
                  <span className="scale-locked-meta">
                    {4 * scaleDivisor(scale)} × {4 * scaleDivisor(scale)} km / sector
                  </span>
                </div>
                {scale !== "OneToNineteen" && (
                  <div className="banner warn" style={{ marginTop: 6 }}>
                    <WarningCircle size={14} weight="fill" />
                    <span>
                      Opened legacy {formatScale(scale)} project.
                    </span>
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => {
                        setScale("OneToNineteen");
                        reportStatus("Switched project scale to standard 1:19.");
                      }}
                    >
                      Use 1:19
                    </button>
                  </div>
                )}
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
                    {fullCoverageMode
                      ? `Full (${effectiveMaxTiles.toLocaleString()} land)`
                      : effectiveMaxTiles === 1
                        ? `${4 * scaleDivisor(scale)} × ${4 * scaleDivisor(scale)} km`
                        : `up to ${effectiveMaxTiles.toLocaleString()} sectors`}
                  </span>
                </div>
                <div className="sector-grid">
                  {SECTOR_BUDGETS.map((n) => (
                    <button
                      key={n}
                      type="button"
                      aria-pressed={!fullCoverageMode && maxTiles === n}
                      className={`sector-btn ${!fullCoverageMode && maxTiles === n ? "active" : ""}`}
                      onClick={() => {
                        setFullCoverageMode(false);
                        setMaxTiles(n);
                      }}
                    >
                      {n}
                    </button>
                  ))}
                  <button
                    type="button"
                    aria-pressed={fullCoverageMode}
                    className={`sector-btn ${fullCoverageMode ? "active" : ""}`}
                    title={`Cover up to 100% of ${selectedPlace.name} (max ${MAX_SECTOR_BUDGET.toLocaleString()} land sectors)`}
                    onClick={handleCoverFullSelection}
                  >
                    Full
                  </button>
                </div>
                <div className="sector-custom-row">
                  <input
                    type="number"
                    min={1}
                    max={MAX_SECTOR_BUDGET}
                    className="text-input mono"
                    aria-label="Custom sector budget"
                    value={effectiveMaxTiles}
                    onChange={(e) => {
                      const v = Number(e.target.value);
                      if (Number.isFinite(v) && v >= 1) {
                        setFullCoverageMode(false);
                        setMaxTiles(Math.min(MAX_SECTOR_BUDGET, Math.round(v)));
                      }
                    }}
                  />
                  <span className="field-hint">
                    1–{MAX_SECTOR_BUDGET.toLocaleString()} (max)
                  </span>
                </div>
              </div>

              {hasRealBoundary && (
                <div className="boundary-clip-row">
                  <label>
                    <input
                      type="checkbox"
                      checked={clipToBoundary}
                      onChange={(e) => setClipToBoundary(e.target.checked)}
                    />
                    <span>Clip to real geopolitical border</span>
                  </label>
                  <span className="field-hint">
                    {gridStats.isPolygonFiltered ? "Land-only grid" : "Polygon"}
                  </span>
                </div>
              )}

              <div className="boundary-clip-row">
                <label title="Optional personal/non-commercial EOX Sentinel-2 Cloudless 2024 aerial orthophoto ground blanket (CC BY-NC-SA 4.0)">
                  <input
                    type="checkbox"
                    checked={includeSatelliteAerial}
                    onChange={(e) => setIncludeSatelliteAerial(e.target.checked)}
                  />
                  <span>Satellite Ground Imagery</span>
                </label>
                <span className="field-hint">
                  EOX CC BY-NC-SA
                </span>
              </div>

              <div className="field-group">
                <div className="field-head">
                  <span>Data Source</span>
                </div>
                <div className="segmented-track cols-3">
                  <button
                    type="button"
                    disabled={applyingDelta}
                    aria-pressed={sourceKind === "live"}
                    className={`segmented-btn ${sourceKind === "live" ? "active" : ""}`}
                    onClick={() => handleSourceChange("live")}
                  >
                    Live OSM
                  </button>
                  <button
                    type="button"
                    disabled={applyingDelta}
                    aria-pressed={sourceKind === "pbf"}
                    className={`segmented-btn ${sourceKind === "pbf" ? "active" : ""}`}
                    onClick={() => handleSourceChange("pbf")}
                  >
                    Local PBF
                  </button>
                  <button
                    type="button"
                    disabled={applyingDelta}
                    aria-pressed={sourceKind === "demo"}
                    className={`segmented-btn ${sourceKind === "demo" ? "active" : ""}`}
                    onClick={() => handleSourceChange("demo")}
                  >
                    Demo
                  </button>
                </div>

                {sourceKind === "pbf" && (
                  <>
                    <div className="pbf-row">
                      <input
                        type="text"
                        className="text-input mono"
                        disabled={applyingDelta}
                        placeholder="C:\maps\region-latest.osm.pbf"
                        value={pbfPath}
                        onChange={(e) => {
                          dirtySettingsFieldsRef.current.add("pbfPath");
                          setPbfPath(e.target.value);
                        }}
                        onBlur={(e) => handleCommitManualPbfPath(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            handleCommitManualPbfPath(pbfPath);
                          }
                        }}
                      />
                      <button
                        type="button"
                        className="btn secondary compact"
                        disabled={busy || applyingDelta}
                        onClick={() =>
                          pickPbfFile().then((r) => {
                            if (r.path) handleSelectSavedPbf(r.path);
                          })
                        }
                      >
                        Browse
                      </button>
                    </div>

                    {savedPbfMissing && (
                      <div className="banner warn" style={{ marginTop: 6 }}>
                        <WarningCircle size={14} weight="fill" />
                        <span>
                          Your previous saved <code className="mono">.osm.pbf</code> path was not found on disk. Pick another file below or download the latest snapshot.
                        </span>
                      </div>
                    )}

                    {savedPbfEntries.length > 0 && (
                      <div className="saved-pbf-section" aria-label="Saved local PBF extracts">
                        <div className="field-head">
                          <span>Remembered Local Extracts</span>
                          <span className="field-hint">Persists across updates</span>
                        </div>
                        <div className="saved-pbf-chips">
                          {savedPbfEntries.map((entry) => {
                            const isActive = isSameLocalPath(
                              entry.path,
                              effectivePbfPath,
                              caseInsensitivePaths
                            );
                            return (
                              <div
                                key={entry.path}
                                className={`saved-pbf-chip ${isActive ? "active" : ""} ${!entry.exists ? "missing" : ""}`}
                                aria-disabled={busy || applyingDelta || !entry.exists}
                                title={`${entry.path}${entry.base_timestamp_unix ? ` · Snapshot ${formatUnixDateShort(entry.base_timestamp_unix)}` : ""}`}
                                onClick={() => {
                                  if (!busy && !applyingDelta && entry.exists) {
                                    handleSelectSavedPbf(entry.path);
                                  }
                                }}
                                role="button"
                                tabIndex={0}
                                onKeyDown={(e) => {
                                  if (
                                    (e.key === "Enter" || e.key === " ") &&
                                    !busy &&
                                    !applyingDelta &&
                                    entry.exists
                                  ) {
                                    e.preventDefault();
                                    handleSelectSavedPbf(entry.path);
                                  }
                                }}
                              >
                                <span className="saved-pbf-name">{entry.filename}</span>
                                <span className="saved-pbf-size">
                                  {entry.exists ? formatBytes(entry.bytes) : "Missing"}
                                </span>
                                {entry.delta_active && entry.delta_applied_diffs > 0 && (
                                  <span className="saved-pbf-delta-pill">
                                    +{entry.delta_applied_diffs}
                                    {entry.cadence === "hour"
                                      ? "h"
                                      : entry.cadence === "minute"
                                        ? "m"
                                        : "d"}
                                  </span>
                                )}
                                {!entry.in_cache && (
                                  <button
                                    type="button"
                                    disabled={busy || applyingDelta}
                                    className="saved-pbf-remove"
                                    aria-label={`Forget ${entry.filename}`}
                                    title="Remove from remembered list"
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      handleRemoveSavedPbf(entry.path);
                                    }}
                                  >
                                    ×
                                  </button>
                                )}
                              </div>
                            );
                          })}
                        </div>
                      </div>
                    )}

                    {effectivePbfPath && (
                      <div className={`pbf-delta-card tone-${deltaStatusBadge.tone}`}>
                        <div className="pbf-delta-head">
                          <span>{deltaStatusBadge.headline}</span>
                          {activeCachedPbfEntry?.base_timestamp_unix && (
                            <span className="field-hint mono">
                              Base {formatUnixDateShort(activeCachedPbfEntry.base_timestamp_unix)}
                            </span>
                          )}
                        </div>
                        <p className="pbf-delta-detail">{deltaStatusBadge.detail}</p>
                        <div className="pbf-delta-actions">
                          {applyingDelta ? (
                            <button
                              type="button"
                              className="btn danger compact"
                              onClick={handleCancelPbfDelta}
                            >
                              <Stop size={12} weight="fill" />
                              Cancel Delta
                            </button>
                          ) : (
                            <>
                              <button
                                type="button"
                                className="btn secondary compact"
                                disabled={busy || checkingDelta}
                                onClick={() => void handleCheckPbfDelta()}
                                title="Check upstream OpenStreetMap daily/hourly replication diffs without downloading"
                              >
                                {checkingDelta ? (
                                  <SpinnerGap size={12} className="spin" />
                                ) : (
                                  <ArrowsClockwise size={12} />
                                )}
                                Check Diffs
                              </button>
                              <button
                                type="button"
                                className="btn primary compact"
                                disabled={
                                  busy ||
                                  checkingDelta ||
                                  (deltaCheckResult !== null &&
                                    (!deltaCheckResult.supported ||
                                      deltaCheckResult.recommend_full_refresh ||
                                      deltaCheckResult.pending_diffs === 0))
                                }
                                onClick={handleApplyPbfDelta}
                                title="Download and merge only recent .osc.gz diffs into a sidecar overlay (base .osm.pbf stays untouched)"
                              >
                                <DownloadSimple size={12} weight="bold" />
                                Delta Update (.osc.gz)
                              </button>
                              {(activeCachedPbfEntry?.delta_active ||
                                deltaCheckResult?.delta_active) && (
                                <button
                                  type="button"
                                  className="btn secondary compact"
                                  disabled={busy || checkingDelta}
                                  onClick={() => void handleResetPbfDelta()}
                                  title="Remove incremental .wfdelta sidecar overlay (base .osm.pbf stays untouched)"
                                >
                                  <Trash size={12} />
                                  Reset Delta
                                </button>
                              )}
                            </>
                          )}
                        </div>
                      </div>
                    )}

                    {preBuildPbfCoverageWarning && (
                      <div className="banner warn" style={{ marginTop: 6 }}>
                        <WarningCircle size={14} weight="fill" />
                        <span>{preBuildPbfCoverageWarning}</span>
                      </div>
                    )}

                    <div className="pbf-guide-card">
                      <div className="pbf-guide-head">
                        <span>What is a Local .osm.pbf?</span>
                        {recommendedPbfExtract && (
                          <span className="field-hint mono">
                            {recommendedPbfExtract.local_bytes
                              ? `Saved ${formatBytes(recommendedPbfExtract.local_bytes)}`
                              : recommendedPbfExtract.partial_bytes &&
                                  recommendedPbfExtract.partial_total_bytes
                                ? `Paused ${formatBytes(recommendedPbfExtract.partial_bytes)} / ${formatBytes(recommendedPbfExtract.partial_total_bytes)}`
                                : `~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)}`}
                          </span>
                        )}
                      </div>
                      <p className="pbf-guide-text">
                        A free daily OpenStreetMap file stored on your PC — unlocks fast unlimited{" "}
                        {MAX_LIVE_OVERPASS_SECTORS + 1}–{MAX_SECTOR_BUDGET.toLocaleString()}-sector builds with zero Overpass caps. Multi-stream transfers support live speed/ETA and pause/resume.
                      </p>

                      <div className="streams-row" aria-label="Parallel download streams">
                        <span className="streams-label">
                          Streams
                          {pbfStreams === 0 && recommendedPbfExtract?.recommended_streams
                            ? ` (Auto: ${recommendedPbfExtract.recommended_streams}×)`
                            : ""}
                        </span>
                        <div className="streams-chips">
                          {[0, 4, 8, 16, 32, 64, 100].map((n) => (
                            <button
                              key={n}
                              type="button"
                              disabled={busy}
                              aria-pressed={pbfStreams === n}
                              className={`stream-chip ${pbfStreams === n ? "active" : ""}`}
                              title={
                                n === 0
                                  ? "Auto: 24 parallel streams on Planet S3/CDN, polite 4 on Geofabrik (adaptive 429 backoff)"
                                  : `Use up to ${n} parallel HTTP Range streams (auto-throttles down on HTTP 429)`
                              }
                              onClick={() => handlePbfStreamsChange(n)}
                            >
                              {n === 0 ? "Auto" : `${n}`}
                            </button>
                          ))}
                        </div>
                      </div>

                      {recommendedPbfExtract && (
                        <div className="pbf-guide-actions">
                          {downloadingPbfKey === recommendedPbfExtract.key ? (
                            <button
                              type="button"
                              className="btn danger compact"
                              onClick={handleCancelGeofabrik}
                            >
                              <Stop size={13} weight="fill" />
                              Pause &amp; Save
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="btn primary compact btn-wrap"
                              disabled={busy}
                              onClick={() => handleDownloadGeofabrik(recommendedPbfExtract, false)}
                            >
                              <DownloadSimple size={14} weight="bold" />
                              {confirmLargePbfKey === recommendedPbfExtract.key
                                ? `Confirm ${recommendedPbfExtract.label} (~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)})`
                                : recommendedPbfExtract.partial_bytes &&
                                    recommendedPbfExtract.partial_total_bytes
                                  ? `Resume ${recommendedPbfExtract.label} (${Math.round((recommendedPbfExtract.partial_bytes / recommendedPbfExtract.partial_total_bytes) * 100)}%)`
                                  : recommendedPbfExtract.local_path
                                    ? `Update Latest ${recommendedPbfExtract.label}`
                                    : `1-Click Latest ${recommendedPbfExtract.label} (~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)})`}
                            </button>
                          )}
                          {recommendedPbfExtract.partial_bytes &&
                            downloadingPbfKey !== recommendedPbfExtract.key && (
                              <button
                                type="button"
                                className="btn secondary compact"
                                disabled={busy}
                                title="Delete paused partial download and start fresh next time"
                                onClick={() => void handleDiscardPartialPbf(recommendedPbfExtract)}
                              >
                                <Trash size={12} />
                                Discard
                              </button>
                            )}
                          {recommendedPbfExtract.local_path &&
                            !isSameLocalPath(
                              pbfPath,
                              recommendedPbfExtract.local_path,
                              caseInsensitivePaths
                            ) && (
                              <button
                                type="button"
                                className="btn secondary compact"
                                disabled={busy}
                                onClick={() =>
                                  handleSelectSavedPbf(recommendedPbfExtract.local_path!)
                                }
                              >
                                Use Saved
                              </button>
                            )}
                        </div>
                      )}
                      <div className="pbf-guide-links">
                        <a
                          href={recommendedPbfExtract?.browse_url ?? "https://download.geofabrik.de/"}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="pbf-ext-link"
                        >
                          Geofabrik.de <ArrowSquareOut size={12} />
                        </a>
                        <a
                          href="https://planet.openstreetmap.org/"
                          target="_blank"
                          rel="noopener noreferrer"
                          className="pbf-ext-link"
                        >
                          Planet OSM <ArrowSquareOut size={12} />
                        </a>
                        {recommendedPbfExtract && (
                          <button
                            type="button"
                            className="pbf-ext-link pbf-copy-btn"
                            title="Copy direct -latest.osm.pbf download URL for IDM / FDM"
                            onClick={() =>
                              void handleCopyPbfUrl(
                                recommendedPbfExtract.url,
                                recommendedPbfExtract.label
                              )
                            }
                          >
                            <Copy size={12} />
                            Copy URL (IDM/FDM)
                          </button>
                        )}
                      </div>
                    </div>
                  </>
                )}

                {missingPbfPath && (
                  <div className="banner warn">
                    <WarningCircle size={15} weight="fill" />
                    <span>
                      Click <strong>1-Click Latest</strong> above to download automatically, pick an existing file via Browse, or switch to Live OSM.
                    </span>
                  </div>
                )}

                {canDownloadGeofabrik &&
                  sourceKind === "live" &&
                  recommendedPbfExtract &&
                  (downloadingPbfKey === recommendedPbfExtract.key ? (
                    <button
                      type="button"
                      className="btn danger"
                      onClick={handleCancelGeofabrik}
                    >
                      <Stop size={14} weight="fill" />
                      Pause &amp; Save Download
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn secondary btn-wrap"
                      disabled={busy}
                      onClick={() => handleDownloadGeofabrik(recommendedPbfExtract, false)}
                    >
                      <DownloadSimple size={14} />
                      {confirmLargePbfKey === recommendedPbfExtract.key
                        ? `Confirm ${recommendedPbfExtract.label} (~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)})`
                        : recommendedPbfExtract.partial_bytes &&
                            recommendedPbfExtract.partial_total_bytes
                          ? `Resume ${recommendedPbfExtract.label} (${Math.round((recommendedPbfExtract.partial_bytes / recommendedPbfExtract.partial_total_bytes) * 100)}%)`
                          : `Download Latest ${recommendedPbfExtract.label} (~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)})`}
                    </button>
                  ))}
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

              {activeServerPlanError ? (
                <div className="banner warn banner-stack">
                  <div className="banner-top-row">
                    <WarningCircle size={15} weight="fill" />
                    <span>{activeServerPlanError}</span>
                  </div>
                  <div className="banner-actions-row">
                    <button
                      type="button"
                      className="banner-action primary"
                      onClick={() => void handleOpenAtlas19FromBanner()}
                      title="Open the 1-Click 1:19 Multi-Part Builder pre-selected for this region"
                    >
                      Keep 1:19 (Multi-Part)
                    </button>
                  </div>
                </div>
              ) : !gridStats.isExact ? (
                <div className="banner warn banner-stack">
                  <div className="banner-top-row">
                    <WarningCircle size={15} weight="fill" />
                    <span>
                      Estimate: ~{gridStats.totalSectors.toLocaleString()} land sectors at{" "}
                      {formatScale(scale)} (exceeds single-archive cap of{" "}
                      {MAX_SECTOR_BUDGET.toLocaleString()}). Build at full{" "}
                      <strong>1:19 quality</strong> via modular Multi-Part Earth with zero scale reduction.
                    </span>
                  </div>
                  <div className="banner-actions-row">
                    <button
                      type="button"
                      className="banner-action primary"
                      onClick={() => void handleOpenAtlas19FromBanner()}
                      title="Open the 1-Click 1:19 Multi-Part Builder pre-selected for this region with zero quality reduction"
                    >
                      Keep 1:19 (Multi-Part)
                    </button>
                  </div>
                </div>
              ) : gridStats.totalSectors > effectiveMaxTiles ? (
                <div className="banner warn banner-stack">
                  <div className="banner-top-row">
                    <WarningCircle size={15} weight="fill" />
                    <span>
                      Sample: {plannedSectors.toLocaleString()} of{" "}
                      {gridStats.totalSectors.toLocaleString()}{" "}
                      {gridStats.isPolygonFiltered ? "land " : ""}sectors (
                      {coveragePct >= 1
                        ? `${coveragePct.toFixed(1)}%`
                        : `${coveragePct.toFixed(2)}%`}
                      {" · "}~{Math.round(gridStats.coveredKmW).toLocaleString()} ×{" "}
                      {Math.round(gridStats.coveredKmH).toLocaleString()} km).{" "}
                      {gridStats.totalSectors <= MAX_SECTOR_BUDGET
                        ? "Click Cover 100% to build the entire selection at 1:19."
                        : "Use 1:19 Multi-Part Builder to cover this full region with zero quality reduction."}
                    </span>
                  </div>
                  <div className="banner-actions-row">
                    {gridStats.totalSectors > MAX_SECTOR_BUDGET ? (
                      <button
                        type="button"
                        className="banner-action primary"
                        onClick={() => void handleOpenAtlas19FromBanner()}
                      >
                        Keep 1:19 (Multi-Part)
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="banner-action"
                        onClick={handleCoverFullSelection}
                      >
                        Cover 100%
                      </button>
                    )}
                  </div>
                </div>
              ) : (
                <div className="banner ok">
                  <CheckCircle size={15} weight="fill" />
                  <span>
                    Full 100% coverage · {plannedSectors.toLocaleString()}{" "}
                    {gridStats.isPolygonFiltered
                      ? offlineDemo
                        ? "land-intersecting sectors (synthetic demo tiles — unclipped)"
                        : clipToBoundary
                          ? "land-intersecting sectors (boundary-clipped vectors)"
                          : "land-intersecting sectors (unclipped tile context)"
                      : `sector${plannedSectors === 1 ? "" : "s"}`}
                    .
                  </span>
                </div>
              )}

              {exceedsLiveOverpassCap && (
                <div className="banner warn banner-stack">
                  <div className="banner-top-row">
                    <WarningCircle size={15} weight="fill" />
                    <span>
                      Live Overpass caps at {MAX_LIVE_OVERPASS_SECTORS} sectors per build. For{" "}
                      {plannedSectors.toLocaleString()}-sector builds, download the latest free OpenStreetMap{" "}
                      <code className="mono">.osm.pbf</code> extract once (always fetches today&apos;s newest snapshot):
                    </span>
                  </div>
                  <div className="banner-actions-row">
                    {recommendedPbfExtract &&
                      (downloadingPbfKey === recommendedPbfExtract.key ? (
                        <button
                          type="button"
                          className="banner-action"
                          onClick={handleCancelGeofabrik}
                        >
                          Cancel Download
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="banner-action primary"
                          disabled={busy}
                          onClick={() => handleDownloadGeofabrik(recommendedPbfExtract, false)}
                        >
                          {confirmLargePbfKey === recommendedPbfExtract.key
                            ? `Confirm ~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)}`
                            : `1-Click Latest ${recommendedPbfExtract.label} (~${formatBytes(recommendedPbfExtract.approx_mb * 1024 * 1024)})`}
                        </button>
                      ))}
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => handleSourceChange("pbf")}
                    >
                      Local PBF
                    </button>
                    <a
                      href={recommendedPbfExtract?.browse_url ?? "https://download.geofabrik.de/"}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="banner-action"
                    >
                      Geofabrik.de ↗
                    </a>
                    <button
                      type="button"
                      className="banner-action"
                      onClick={() => handleSourceChange("demo")}
                    >
                      Demo
                    </button>
                  </div>
                </div>
              )}

              {(outputSizeEstimate.storageTier === "heavy" ||
                outputSizeEstimate.storageTier === "massive") && (
                <div className="banner warn">
                  <WarningCircle size={15} weight="fill" />
                  <span>
                    Large estimated output:{" "}
                    <strong>
                      {formatByteRange(
                        outputSizeEstimate.totalMinBytes,
                        outputSizeEstimate.totalMaxBytes
                      )}
                    </strong>{" "}
                    total disk ({activeExporterLabel} mod + cache). Ensure sufficient free space or choose a coarser scale / smaller budget.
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
                          dirtySettingsFieldsRef.current.add("gameTarget");
                          setGameTarget("ets2");
                          persistSettings({ game_target: "ets2" });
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
                          dirtySettingsFieldsRef.current.add("gameTarget");
                          setGameTarget("ats");
                          persistSettings({ game_target: "ats" });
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
                  {progress?.stage === "pbf"
                    ? "Downloading .osm.pbf"
                    : progress?.stage === "update"
                      ? "Updating Studio"
                      : progress?.stage ?? busyLabel}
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
              {progress &&
                (typeof progress.downloaded_bytes === "number" ||
                  typeof progress.speed_bps === "number" ||
                  typeof progress.eta_seconds === "number") && (
                  <div className="progress-meta-row mono">
                    <span>
                      {typeof progress.downloaded_bytes === "number"
                        ? progress.total_bytes
                          ? `${formatBytes(progress.downloaded_bytes)} / ${formatBytes(progress.total_bytes)}`
                          : formatBytes(progress.downloaded_bytes)
                        : ""}
                    </span>
                    <span>
                      {[
                        formatTransferSpeed(progress.speed_bps),
                        progress.active_streams && progress.active_streams > 0
                          ? `${progress.active_streams}×`
                          : "",
                        typeof progress.eta_seconds === "number" && progress.eta_seconds > 0
                          ? `ETA ${formatEta(progress.eta_seconds)} (${formatEtaClock(progress.eta_seconds)})`
                          : "",
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </div>
                )}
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
              ) : downloadingPbfKey !== null ? (
                <div className="btn-row-2">
                  <button type="button" className="btn" disabled>
                    <SpinnerGap size={15} className="spin" />
                    Downloading...
                  </button>
                  <button
                    type="button"
                    className="btn danger"
                    onClick={handleCancelGeofabrik}
                  >
                    <Stop size={14} weight="fill" />
                    Pause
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

              {selectedPlugin === "scs" && hasFreshBuild && scale === "OneToNineteen" && (
                <button
                  type="button"
                  className="btn secondary"
                  onClick={() => void handleAddBuiltToAtlas19(activeCatalogSlug, selectedPlace.name)}
                  disabled={busy}
                  title="Exports this 1:19 region into the shared wf_earth19 Global Atlas as an independent part mod and rebuilds the shared Core"
                >
                  <RocketLaunch size={14} weight="bold" />
                  Add to 1:19 Global Atlas (wf_earth19)
                </button>
              )}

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
