export type ScaleMode = "OneToOne" | "OneToFive" | "OneToTen" | "OneToNineteen";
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

export interface BuildProjectResponse {
  project_id: string;
  tiles: string[];
  total_estimated_tiles: number;
  selection_name: string;
  road_count: number;
  building_count: number;
  used_live_osm: boolean;
  used_live_dem?: boolean;
  fallback_reason?: string | null;
  failed_tiles?: string[];
  partial_coverage_warning?: string | null;
  attribution: AttributionEntry[];
  has_non_commercial: boolean;
  dem_resolution?: number;
  built_bbox?: [number, number, number, number] | null;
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

export async function searchAtlas(query: string): Promise<AtlasSearchResult[]> {
  const res = await fetch(`/api/atlas/search?q=${encodeURIComponent(query)}`);
  if (!res.ok) return [];
  return res.json();
}

export async function listPlugins(): Promise<PluginManifest[]> {
  const res = await fetch("/api/plugins");
  if (!res.ok) throw new Error(`Failed to list plugins: ${res.status}`);
  return res.json();
}

export async function probePlugin(id: string, gameTarget = "ets2"): Promise<PluginEvent> {
  const res = await fetch(
    `/api/plugins/${encodeURIComponent(id)}/probe?game=${encodeURIComponent(gameTarget)}`,
    { method: "POST" }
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
  }
): Promise<BuildProjectResponse> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/build`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Build failed"));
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
  }
): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/export`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(await readApiError(res, "Export failed"));
  return res.json();
}

export async function openExportFolder(projectId: string): Promise<PluginEvent> {
  const res = await fetch(`/api/projects/${encodeURIComponent(projectId)}/open-export`, {
    method: "POST",
  });
  if (!res.ok) throw new Error(await readApiError(res, "Open export folder failed"));
  return res.json();
}

export async function installEts2Mod(
  projectId: string,
  gameTarget = "ets2",
  dlcMode?: string,
  perfTier?: string
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/install-ets2?${params.toString()}`,
    { method: "POST" }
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
  perfTier?: string
): Promise<PluginEvent> {
  const params = new URLSearchParams({ game: gameTarget });
  if (dlcMode) params.set("dlc_mode", dlcMode);
  if (perfTier) params.set("perf_tier", perfTier);
  const res = await fetch(
    `/api/projects/${encodeURIComponent(projectId)}/launch-ets2-editor?${params.toString()}`,
    { method: "POST" }
  );
  if (!res.ok)
    throw new Error(
      await readApiError(res, `Launch ${gameTarget.toUpperCase()} Editor failed`)
    );
  return res.json();
}

export async function downloadGeofabrikPbf(
  countryCode: string
): Promise<{ path: string; bytes: number; cached: boolean }> {
  const res = await fetch("/api/sources/geofabrik", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ country_code: countryCode }),
  });
  if (!res.ok) throw new Error(`Geofabrik download failed: ${res.status}`);
  return res.json();
}

export async function pickPbfFile(): Promise<{ path: string | null }> {
  const res = await fetch("/api/dialog/pick-pbf", { method: "POST" });
  if (!res.ok) return { path: null };
  return res.json();
}
