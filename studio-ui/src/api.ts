export type ScaleMode =
  | "OneToOne"
  | "OneToFive"
  | "OneToTen"
  | "OneToNineteen"
  | "OneToFifty"
  | "OneToOneHundred"
  | "OneToTwoHundredFifty";
export type DataPreset = "Fast" | "Balanced" | "Ultra";

export interface PluginManifest {
  id: string;
  name: string;
  executable: string;
}

export interface PluginEvent {
  status: string;
  message: string;
  data?: Record<string, unknown>;
}

export interface AttributionEntry {
  dataset: string;
  license: string;
  non_commercial: boolean;
}

export interface AtlasSearchResult {
  name: string;
  display_name: string;
  scope: "continent" | "country" | "region" | "city";
  country_code?: string;
  bbox: [number, number, number, number];
  center: [number, number];
  geojson?: unknown;
}

export interface AtlasRouteResponse {
  points: [number, number][];
  distance_km: number;
  bbox: [number, number, number, number];
  estimated_tiles: number;
  corridor_tiles: number;
  used_live_osrm: boolean;
}

export interface BuildProjectResponse {
  project_id: string;
  tiles: string[];
  total_estimated_tiles: number;
  selection_name: string;
  road_count: number;
  building_count: number;
  used_live_osm: boolean;
  used_live_dem?: boolean;
  used_copernicus_dem?: boolean;
  used_worldcover?: boolean;
  fallback_reason?: string | null;
  failed_tiles?: string[];
  partial_coverage_warning?: string | null;
  attribution: AttributionEntry[];
  has_non_commercial: boolean;
  dem_resolution?: number;
  built_bbox?: [number, number, number, number] | null;
  pbf_path?: string | null;
  pbf_generation_key?: string | null;
}

export interface ValidationLevelResult {
  id: string;
  label: string;
  status: "passed" | "failed" | "unverified";
  detail: string;
}

export interface ValidationReport {
  certification_status:
    | "failed"
    | "unverified_runtime"
    | "preview_loaded"
    | "editor_validated"
    | "playable_certified";
  playable_certified: boolean;
  levels: ValidationLevelResult[];
  errors: string[];
  warnings: string[];
  metrics?: Record<string, unknown>;
}

export interface ProjectSummary {
  id: string;
  selection_name: string;
  origin_lat: number;
  origin_lon: number;
  scale: ScaleMode;
  preset: DataPreset;
  tiles: string[];
  bbox?: [number, number, number, number] | null;
  disk_bytes: number;
  updated_at_unix: number;
  exported_files: string[];
  road_count?: number;
  building_count?: number;
  spawn_lat?: number | null;
  spawn_lon?: number | null;
  spawn_label?: string | null;
  route_waypoints?: [number, number][] | null;
  max_tiles?: number | null;
  has_boundary?: boolean;
  boundary_missing?: boolean;
  clip_to_boundary?: boolean | null;
  offline_demo?: boolean | null;
  include_non_commercial?: boolean | null;
  attribution?: AttributionEntry[];
  has_non_commercial?: boolean;
  metadata_consistent?: boolean;
  pbf_path?: string | null;
  pbf_generation_key?: string | null;
  selection_bbox?: [number, number, number, number] | null;
  selection_center?: [number, number] | null;
}

export interface AtlasPlanSectorsResponse {
  total_land_tiles: number;
  selected_tiles: number;
  is_exact: boolean;
  tile_ids: string[];
  preview_rects: [number, number, number, number][];
  preview_sectors?: [number, number, number, number][][];
  query_bbox: [number, number, number, number];
  query_bboxes: [number, number, number, number][];
}

export type PlanSectorsResult =
  | { ok: true; plan: AtlasPlanSectorsResponse }
  | { ok: false; status: number; error: string };

export interface BoundaryFetchOutcome {
  status: number;
  result: AtlasSearchResult | null;
}

export interface ProgressFrame {
  type: "progress";
  project_id?: string;
  stage?: string;
  current?: number;
  total?: number;
  pct?: number;
  message: string;
  downloaded_bytes?: number;
  total_bytes?: number | null;
  resumed_bytes?: number;
  speed_bps?: number;
  eta_seconds?: number | null;
  active_streams?: number;
  target_streams?: number;
}

declare global {
  interface Window {
    __WF_TOKEN__?: string;
  }
}

export function getSessionToken(): string | null {
  if (typeof window !== "undefined" && typeof window.__WF_TOKEN__ === "string" && window.__WF_TOKEN__) {
    return window.__WF_TOKEN__;
  }
  if (typeof document !== "undefined") {
    const meta = document.querySelector('meta[name="wf-token"]');
    const content = meta?.getAttribute("content")?.trim();
    if (content) return content;
  }
  return null;
}

function authHeaders(extra?: Record<string, string>): Record<string, string> {
  const headers: Record<string, string> = { ...(extra ?? {}) };
  const token = getSessionToken();
  if (token) {
    headers["X-WF-Token"] = token;
  }
  return headers;
}

export function getJobWsUrl(jobId = "default"): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  const token = getSessionToken();
  const qs = token ? `?token=${encodeURIComponent(token)}` : "";
  return `${proto}//${window.location.host}/api/jobs/${encodeURIComponent(jobId)}/ws${qs}`;
}

async function readApiError(res: Response, fallback: string): Promise<string> {
  try {
    const body = (await res.json()) as { message?: string };
    if (body?.message) return body.message;
  } catch {
    // ignore non-JSON body
  }
  return `${fallback} (HTTP ${res.status})`;
}

export async function searchAtlas(
  query: string,
  signal?: AbortSignal
): Promise<AtlasSearchResult[]> {
  const res = await fetch(`/api/atlas/search?q=${encodeURIComponent(query)}`, { signal });
  if (!res.ok) return [];
  return res.json();
}

export async function fetchAtlasBoundary(
  query: string,
  scope?: string,
  countryCode?: string,
  signal?: AbortSignal,
  lat?: number,
  lon?: number,
  clipBbox?: [number, number, number, number]
): Promise<BoundaryFetchOutcome> {
  const params = new URLSearchParams({ q: query });
  if (scope) params.set("scope", scope);
  if (countryCode) params.set("country_code", countryCode);
  if (typeof lat === "number" && Number.isFinite(lat)) params.set("lat", lat.toFixed(4));
  if (typeof lon === "number" && Number.isFinite(lon)) params.set("lon", lon.toFixed(4));
  if (clipBbox && clipBbox.every((v) => Number.isFinite(v))) {
    params.set("clip_south", clipBbox[0].toFixed(3));
    params.set("clip_west", clipBbox[1].toFixed(3));
    params.set("clip_north", clipBbox[2].toFixed(3));
    params.set("clip_east", clipBbox[3].toFixed(3));
  }
  const res = await fetch(`/api/atlas/boundary?${params.toString()}`, { signal });
  if (!res.ok) return { status: res.status, result: null };
  return { status: res.status, result: await res.json() };
}

export async function planAtlasSectors(
  payload: {
    boundary_geojson: unknown;
    anchor_lat: number;
    anchor_lon: number;
    scale: ScaleMode;
    max_tiles?: number;
  },
  signal?: AbortSignal
): Promise<PlanSectorsResult> {
  const res = await fetch("/api/atlas/plan-sectors", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
    signal,
  });
  if (!res.ok) {
    return {
      ok: false,
      status: res.status,
      error: await readApiError(res, "Sector planning failed"),
    };
  }
  return { ok: true, plan: await res.json() };
}

export async function getProjectBoundary(
  projectId: string,
  signal?: AbortSignal
): Promise<unknown | null> {
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/boundary`,
    { signal }
  );
  if (!res.ok) return null;
  return res.json();
}

export async function planAtlasRoute(
  payload: {
    from_lat: number;
    from_lon: number;
    to_lat: number;
    to_lon: number;
    scale: ScaleMode;
    max_tiles?: number;
  },
  signal?: AbortSignal
): Promise<AtlasRouteResponse> {
  const res = await fetch("/api/atlas/route", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
    signal,
  });
  if (!res.ok) throw new Error(await readApiError(res, "Route planning failed"));
  return res.json();
}

export interface PbfCatalogEntry {
  key: string;
  label: string;
  url: string;
  canonical_filename?: string;
  browse_url: string;
  approx_mb: number;
  scope: "country" | "continent" | "planet";
  local_path?: string | null;
  local_bytes?: number | null;
  partial_bytes?: number | null;
  partial_total_bytes?: number | null;
  recommended_streams?: number;
  last_modified?: string | null;
}

export interface AppUpdateInfo {
  current_version: string;
  latest_version?: string | null;
  update_available: boolean;
  release_url: string;
  release_notes: string;
  asset_name?: string | null;
  asset_bytes?: number | null;
  has_sha256: boolean;
  in_place_supported: boolean;
  check_error?: string | null;
}

export interface AppUpdateInstallResponse {
  version: string;
  installer_path: string;
  bytes: number;
  sha256: string;
  launched: boolean;
  release_url: string;
}

export async function checkAppUpdate(force = false): Promise<AppUpdateInfo | null> {
  try {
    const qs = force ? "?force=true" : "";
    const res = await fetch(`/api/app/update-check${qs}`);
    if (!res.ok) return null;
    return res.json();
  } catch {
    return null;
  }
}

export async function installAppUpdate(): Promise<AppUpdateInstallResponse> {
  const res = await fetch("/api/app/update-install", {
    method: "POST",
    headers: authHeaders(),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, `App update failed (${res.status})`));
  }
  return res.json();
}

export async function getSupportedGeofabrikCountries(): Promise<string[]> {
  try {
    const res = await fetch("/api/sources/geofabrik/supported");
    if (!res.ok) return [];
    return res.json();
  } catch {
    return [];
  }
}

export async function getGeofabrikCatalog(): Promise<PbfCatalogEntry[]> {
  try {
    const res = await fetch("/api/sources/geofabrik/catalog");
    if (!res.ok) return [];
    return res.json();
  } catch {
    return [];
  }
}

export async function listPlugins(): Promise<PluginManifest[]> {
  const res = await fetch("/api/plugins");
  if (!res.ok) throw new Error(`Failed to list plugins: ${res.status}`);
  return res.json();
}

export async function probePlugin(id: string, gameTarget = "ets2"): Promise<PluginEvent> {
  const res = await fetch(
    `/api/plugins/${encodeURIComponent(id)}/probe?game=${encodeURIComponent(gameTarget)}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok) throw new Error(await readApiError(res, "Probe failed"));
  return res.json();
}

export async function buildProject(
  projectId: string,
  payload: {
    origin_lat: number;
    origin_lon: number;
    scale: ScaleMode;
    preset: DataPreset;
    include_non_commercial: boolean;
    offline_demo: boolean;
    selection_name?: string;
    selection_scope?: string;
    bbox?: [number, number, number, number];
    max_tiles?: number;
    pbf_path?: string;
    spawn_lat?: number;
    spawn_lon?: number;
    spawn_label?: string;
    route_waypoints?: [number, number][];
    boundary_geojson?: unknown;
    clip_to_boundary?: boolean;
  }
): Promise<BuildProjectResponse> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/build`, {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Build failed"));
  return res.json();
}

export async function listProjects(): Promise<ProjectSummary[]> {
  const res = await fetch("/api/projects");
  if (!res.ok) throw new Error(await readApiError(res, "Failed to list projects"));
  return res.json();
}

export async function deleteProject(id: string): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(id)}`, {
    method: "DELETE",
    headers: authHeaders(),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Delete project failed"));
  return res.json();
}

export async function cancelBuild(id: string): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(id)}/cancel`, {
    method: "POST",
    headers: authHeaders(),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Cancel build failed"));
  return res.json();
}

export async function exportHaulpackManifest(
  id: string,
  gameTarget: "ets2" | "ats" = "ets2"
): Promise<PluginEvent> {
  const res = await fetch(
    `/api/projects/${encodeURIComponent(id)}/export-haulpack?game=${encodeURIComponent(gameTarget)}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok) throw new Error(await readApiError(res, "HaulPack export failed"));
  return res.json();
}

export async function exportProject(
  projectId: string,
  payload: {
    plugin_id: string;
    tile_id: string;
    dlc_mode: string;
    perf_tier: string;
    game_target?: string;
    minecraft_scale?: number;
    building_budget?: number;
  }
): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/export`, {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Export failed"));
  return res.json();
}

export async function getProjectValidation(
  projectId: string,
  gameTarget = "ets2"
): Promise<PluginEvent | null> {
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/validation?game=${encodeURIComponent(gameTarget)}`
  );
  if (!res.ok) return null;
  return res.json();
}

export async function verifyEts2GameLog(
  projectId: string,
  payload: {
    game_target?: string;
    log_path?: string;
    log_kind?: "game" | "editor";
    drive_delivery_verified?: boolean;
    save_reload_verified?: boolean;
  }
): Promise<PluginEvent> {
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/verify-ets2-log`,
    {
      method: "POST",
      headers: authHeaders({ "Content-Type": "application/json" }),
      body: JSON.stringify(payload),
    }
  );
  if (!res.ok) throw new Error(await readApiError(res, "ETS2 log verification failed"));
  return res.json();
}

export async function openExportFolder(projectId: string): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/open-export`, {
    method: "POST",
    headers: authHeaders(),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Open export folder failed"));
  return res.json();
}

export async function installEts2Mod(
  projectId: string,
  gameTarget = "ets2",
  dlcMode?: string,
  perfTier?: string,
  buildingBudget?: number
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  if (typeof buildingBudget === "number") {
    params.set("building_budget", String(buildingBudget));
  }
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/install-ets2?${params.toString()}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok)
    throw new Error(
      await readApiError(res, `Install to ${gameTarget.toUpperCase()} failed`)
    );
  return res.json();
}

export async function launchEts2Editor(
  projectId: string,
  gameTarget = "ets2",
  dlcMode?: string,
  perfTier?: string,
  buildingBudget?: number
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  if (typeof buildingBudget === "number") {
    params.set("building_budget", String(buildingBudget));
  }
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/launch-ets2-editor?${params.toString()}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok)
    throw new Error(
      await readApiError(res, `Launch ${gameTarget.toUpperCase()} Editor failed`)
    );
  return res.json();
}

export async function validateEts2EditorOneShot(
  projectId: string,
  gameTarget = "ets2",
  dlcMode?: string,
  perfTier?: string,
  buildingBudget?: number
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  if (typeof buildingBudget === "number") {
    params.set("building_budget", String(buildingBudget));
  }
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/validate-ets2-editor?${params.toString()}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok)
    throw new Error(
      await readApiError(res, `Auto-validate in ${gameTarget.toUpperCase()} Editor failed`)
    );
  return res.json();
}

export async function downloadGeofabrikPbf(
  countryCode: string,
  forceRefresh = false,
  signal?: AbortSignal,
  streams?: number | null
): Promise<{
  path: string;
  bytes: number;
  cached: boolean;
  verified_online?: boolean;
  resumed_bytes?: number;
  streams_used?: number;
  last_modified?: string | null;
  key: string;
  label: string;
}> {
  const res = await fetch("/api/sources/geofabrik", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({
      country_code: countryCode,
      force_refresh: forceRefresh,
      streams: streams && streams >= 1 ? streams : null,
    }),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, `Geofabrik download failed (${res.status})`));
  }
  return res.json();
}

export async function cancelGeofabrikDownload(countryCode?: string): Promise<PluginEvent> {
  const res = await fetch("/api/sources/geofabrik/cancel", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ country_code: countryCode ?? null }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, `Cancel request failed (${res.status})`));
  }
  return res.json();
}

export async function discardGeofabrikPartial(countryCode: string): Promise<PluginEvent> {
  const res = await fetch("/api/sources/geofabrik/discard-partial", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ country_code: countryCode }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to discard partial download"));
  }
  return res.json();
}

export interface InspectedBuilding {
  id: number;
  name: string;
  address: string;
  use_kind: string;
  height_m: number;
  floors: number;
  roof_shape: string;
  material: string;
  landmark: boolean;
  distance_m: number;
}

export interface InspectedRoad {
  id: number;
  name: string;
  route_ref: string;
  road_class: string;
  lanes: number;
  speed_kph: number;
  surface: string;
  bridge_structure: string;
  distance_m: number;
}

export interface InspectedPointResponse {
  tile_id: string;
  lat: number | null;
  lon: number | null;
  building: InspectedBuilding | null;
  nearest_road: InspectedRoad | null;
}

export interface Route3DResponse {
  points: [number, number, number][];
  source: "route" | "road_spine" | "none";
}

export async function inspectProjectPoint(
  projectId: string,
  x: number,
  z: number,
  tileId: string,
  signal?: AbortSignal
): Promise<InspectedPointResponse> {
  const params = new URLSearchParams({
    x: x.toFixed(2),
    z: z.toFixed(2),
    tile: tileId,
  });
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/inspect-point?${params.toString()}`,
    { signal }
  );
  if (!res.ok) throw new Error(await readApiError(res, "Point inspect failed"));
  return res.json();
}

export async function getProjectRoute3D(
  projectId: string,
  tileId: string,
  signal?: AbortSignal
): Promise<Route3DResponse> {
  const params = new URLSearchParams({ tile: tileId });
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/route-3d?${params.toString()}`,
    { signal }
  );
  if (!res.ok) return { points: [], source: "none" };
  return res.json();
}

export async function createEts2Profile(
  projectId: string,
  gameTarget = "ets2",
  dlcMode?: string,
  perfTier?: string,
  buildingBudget?: number
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  if (typeof buildingBudget === "number") {
    params.set("building_budget", String(buildingBudget));
  }
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/create-ets2-profile?${params.toString()}`,
    { method: "POST", headers: authHeaders() }
  );
  if (!res.ok)
    throw new Error(
      await readApiError(res, `Create ${gameTarget.toUpperCase()} profile failed`)
    );
  return res.json();
}

export async function pickPbfFile(): Promise<{ path: string | null }> {
  const res = await fetch("/api/dialog/pick-pbf", {
    method: "POST",
    headers: authHeaders(),
  });
  if (!res.ok) return { path: null };
  return res.json();
}

// ── Persistent App Settings (`settings.json`) & Incremental `.osc.gz` Delta Updates ───────────

export interface AppSettings {
  version: number;
  revision: number;
  default_pbf_path: string | null;
  saved_pbf_paths: string[];
  preferred_source_kind: "live" | "pbf" | "demo";
  pbf_streams: number;
  game_target: "ets2" | "ats";
  theme: "dark" | "light";
  atlas19_auto_install_by_game: Record<string, boolean>;
}

export interface CachedPbfEntry {
  path: string;
  filename: string;
  bytes: number;
  exists: boolean;
  in_cache: boolean;
  base_timestamp_unix: number | null;
  replication_supported: boolean;
  cadence: "day" | "hour" | "minute" | string;
  delta_active: boolean;
  delta_sequence: number | null;
  delta_timestamp_unix: number | null;
  delta_applied_diffs: number;
  delta_bytes: number;
  pbf_generation_key?: string | null;
}

export interface AppSettingsResponse {
  settings: AppSettings;
  effective_pbf_path: string | null;
  saved_pbf_missing: boolean;
  case_insensitive_paths: boolean;
  cached_pbfs: CachedPbfEntry[];
}

export interface UpdateAppSettingsRequest {
  expected_revision?: number;
  default_pbf_path?: string;
  clear_default_pbf_path?: boolean;
  saved_pbf_paths?: string[];
  remove_saved_pbf_path?: string;
  preferred_source_kind?: "live" | "pbf" | "demo";
  pbf_streams?: number;
  game_target?: "ets2" | "ats";
  theme?: "dark" | "light";
  atlas19_auto_install_by_game?: Record<string, boolean>;
}

export interface PbfDeltaCheckResult {
  path: string;
  supported: boolean;
  reason?: string | null;
  replication_base_url?: string | null;
  cadence: "day" | "hour" | "minute" | string;
  base_bytes: number;
  base_timestamp_unix?: number | null;
  local_sequence?: number | null;
  local_timestamp_unix?: number | null;
  remote_sequence?: number | null;
  remote_timestamp_unix?: number | null;
  pending_diffs: number;
  behind_hours?: number | null;
  outdated_summary?: string | null;
  est_download_mb: number;
  delta_active: boolean;
  delta_bytes: number;
  applied_diffs_total: number;
  recommend_full_refresh: boolean;
  pbf_generation_key?: string | null;
}

export interface PbfDeltaApplyResult {
  path: string;
  applied_now: number;
  downloaded_bytes: number;
  updated_nodes: number;
  updated_ways: number;
  updated_rels: number;
  deleted_elements: number;
  status: PbfDeltaCheckResult;
}

export async function getAppSettings(signal?: AbortSignal): Promise<AppSettingsResponse | null> {
  try {
    const res = await fetch("/api/app/settings", { signal });
    if (!res.ok) return null;
    return res.json();
  } catch {
    return null;
  }
}

export async function updateAppSettings(
  payload: UpdateAppSettingsRequest
): Promise<AppSettingsResponse | null> {
  const res = await fetch("/api/app/settings", {
    method: "PUT",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to save Studio settings"));
  }
  return res.json();
}

export async function checkPbfDelta(
  path: string,
  signal?: AbortSignal
): Promise<PbfDeltaCheckResult> {
  const res = await fetch("/api/sources/pbf/delta-check", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ path }),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Incremental OSM diff check failed"));
  }
  return res.json();
}

export async function applyPbfDelta(
  path: string,
  opId?: string,
  signal?: AbortSignal
): Promise<PbfDeltaApplyResult> {
  const res = await fetch("/api/sources/pbf/delta-apply", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(opId ? { path, op_id: opId } : { path }),
    signal,
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Incremental OSM delta update failed"));
  }
  return res.json();
}

export async function cancelPbfDelta(opts: {
  opId?: string;
  path?: string;
}): Promise<PluginEvent> {
  const body: Record<string, string> = {};
  if (opts.opId) body.op_id = opts.opId;
  if (opts.path) body.path = opts.path;
  const res = await fetch("/api/sources/pbf/delta-cancel", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to cancel delta update"));
  }
  return res.json();
}

export async function deletePbfDelta(path: string): Promise<PluginEvent> {
  const res = await fetch("/api/sources/pbf/delta", {
    method: "DELETE",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ path }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to remove delta overlay"));
  }
  return res.json();
}

// ── Multi-Part 1:19 Global Atlas (`wf_earth19`) ────────────────────────────────────────────────

export interface Atlas19CatalogItem {
  part_tag: string;
  slug: string;
  name: string;
  continent: string;
  bbox: [number, number, number, number];
  center: [number, number];
  pbf_key: string;
  country_codes: string[];
  est_sectors_19: number;
  full_rect_sectors_19?: number;
  est_archive_mb: number;
  preferred_sector_x: number;
  preferred_sector_z: number;
  pbf_cached: boolean;
  pbf_local_path: string | null;
  pbf_source_key?: string | null;
  built: boolean;
  enabled: boolean;
  built_project_id: string | null;
  emitted_sector_count: number;
  archive_bytes: number;
}

export interface Atlas19PartRecord {
  part_tag: string;
  project_id: string;
  slug: string;
  label: string;
  continent: string;
  catalog_slug: string | null;
  game_target: string;
  archive_name: string;
  archive_path: string;
  archive_sha256: string;
  archive_bytes: number;
  package_version: string;
  sector_offset_x: number;
  sector_offset_z: number;
  local_tile_bounds: [number, number, number, number];
  padded_sector_box: [number, number, number, number];
  emitted_sectors: [number, number][];
  gateway_ferry_token: string;
  gateway_ferry_name: string;
  origin_lat: number;
  origin_lon: number;
  road_count: number;
  building_count: number;
  enabled: boolean;
  updated_at_unix: number;
}

export interface Atlas19CoreRecord {
  game_target: string;
  archive_name: string;
  archive_path: string;
  archive_sha256: string;
  archive_bytes: number;
  package_version: string;
  part_count: number;
  ferry_connection_count: number;
  included_part_tags: string[];
  updated_at_unix: number;
}

export interface Atlas19Summary {
  total_curated_regions: number;
  built_part_count: number;
  active_part_count: number;
  total_emitted_sectors: number;
  total_archive_bytes: number;
  total_roads: number;
  total_buildings: number;
  ferry_connection_count: number;
  core_ready: boolean;
  core_needs_rebuild?: boolean;
  recommended_max_simultaneous_sectors: number;
  ram_advisory: string | null;
}

export interface Atlas19StatusResponse {
  atlas_world: string;
  scale: string;
  game_target: string;
  catalog: Atlas19CatalogItem[];
  parts: Atlas19PartRecord[];
  core: Atlas19CoreRecord | null;
  summary: Atlas19Summary;
}

export async function getAtlas19Status(
  gameTarget = "ets2",
  signal?: AbortSignal
): Promise<Atlas19StatusResponse> {
  const res = await fetch(
    `/api/atlas19/status?game=${encodeURIComponent(gameTarget)}`,
    { signal }
  );
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to load 1:19 Global Atlas status"));
  }
  return res.json();
}

export async function exportAtlas19Part(payload: {
  project_id: string;
  game_target?: string;
  catalog_slug?: string | null;
  display_title?: string | null;
  dlc_mode?: string;
  perf_tier?: string;
  building_budget?: number;
  rebuild_core?: boolean;
}): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/export-part", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify(payload),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to export 1:19 Global Atlas part"));
  }
  return res.json();
}

export async function toggleAtlas19Part(
  partTag: string,
  enabled: boolean,
  gameTarget = "ets2"
): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/toggle-part", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ part_tag: partTag, enabled, game_target: gameTarget }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to toggle 1:19 Global Atlas part"));
  }
  return res.json();
}

export async function removeAtlas19Part(
  partTag: string,
  gameTarget = "ets2"
): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/remove-part", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ part_tag: partTag, game_target: gameTarget }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to remove 1:19 Global Atlas part"));
  }
  return res.json();
}

export async function verifyAtlas19Combo(gameTarget = "ets2"): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/verify-combo", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ game_target: gameTarget }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "1:19 Global Atlas combo verification failed"));
  }
  return res.json();
}

export async function installAtlas19Ets2(
  gameTarget = "ets2",
  createProfile = true
): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/install-ets2", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ game_target: gameTarget, create_profile: createProfile }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to install 1:19 Global Atlas"));
  }
  return res.json();
}

export async function validateAtlas19Editor(gameTarget = "ets2"): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/validate-editor", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ game_target: gameTarget }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "ETS2 editor validation for 1:19 Atlas failed"));
  }
  return res.json();
}

export async function rebuildAtlas19Core(gameTarget = "ets2"): Promise<PluginEvent> {
  const res = await fetch("/api/atlas19/rebuild-core", {
    method: "POST",
    headers: authHeaders({ "Content-Type": "application/json" }),
    body: JSON.stringify({ game_target: gameTarget }),
  });
  if (!res.ok) {
    throw new Error(await readApiError(res, "Failed to rebuild 1:19 Global Atlas Core"));
  }
  return res.json();
}
