import type { DataPreset, ProgressFrame, ScaleMode, ValidationReport } from "./api";

/** Short deterministic FNV-1a 32-bit hex hash to prevent project slug collisions. */
export function shortHash(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0").slice(0, 6);
}

/**
 * Generates a collision-free filesystem-safe project slug preserving sign letters
 * (n/s/e/w) for coordinate labels and appending a deterministic hash of name + bbox.
 */
export function slugify(
  name: string,
  bbox?: [number, number, number, number]
): string {
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "_")
      .replace(/^_+|_+$/g, "")
      .slice(0, 24) || "worldforge_region";
  const key = bbox
    ? `${name}|${bbox.map((v) => v.toFixed(4)).join(",")}`
    : name;
  return `${base}_${shortHash(key)}`;
}

export function formatCustomPlaceName(lat: number, lon: number): string {
  const latDir = lat >= 0 ? "N" : "S";
  const lonDir = lon >= 0 ? "E" : "W";
  return `Custom ${Math.abs(lat).toFixed(2)}${latDir} ${Math.abs(lon).toFixed(2)}${lonDir}`;
}

export function formatScale(s: ScaleMode): string {
  switch (s) {
    case "OneToOne":
      return "1:1";
    case "OneToFive":
      return "1:5";
    case "OneToTen":
      return "1:10";
    case "OneToNineteen":
      return "1:19";
    case "OneToFifty":
      return "1:50";
    case "OneToOneHundred":
      return "1:100";
    case "OneToTwoHundredFifty":
      return "1:250";
  }
}

/** Scale divisor matching `src/data/atlas.ts` (kept inline for standalone node test compatibility). */
function getScaleFactor(scale: ScaleMode): number {
  switch (scale) {
    case "OneToOne":
      return 1;
    case "OneToFive":
      return 5;
    case "OneToTen":
      return 10;
    case "OneToNineteen":
      return 19;
    case "OneToFifty":
      return 50;
    case "OneToOneHundred":
      return 100;
    case "OneToTwoHundredFifty":
      return 250;
  }
}

/**
 * Returns a [south, west, north, east] bbox centered at (lat, lon) covering
 * exactly one scaled 4×4 km sector: 4 km at 1:1, 20 km at 1:5, 40 km at 1:10, 76 km at 1:19.
 */
export function scaleAwareClickBbox(
  lat: number,
  lon: number,
  scale: ScaleMode
): [number, number, number, number] {
  const div = getScaleFactor(scale);
  const dLat = (4 * div) / 111.32;
  const dLon = dLat / Math.max(Math.cos((lat * Math.PI) / 180), 0.1);
  return [
    Math.max(-89.9, lat - dLat / 2),
    Math.max(-179.9, lon - dLon / 2),
    Math.min(89.9, lat + dLat / 2),
    Math.min(179.9, lon + dLon / 2),
  ];
}

/** Normalizes two arbitrary corner points [lat, lon] into [south, west, north, east]. */
export function normalizeBbox(
  a: [number, number],
  b: [number, number]
): [number, number, number, number] {
  const south = Math.min(a[0], b[0]);
  const north = Math.max(a[0], b[0]);
  const west = Math.min(a[1], b[1]);
  const east = Math.max(a[1], b[1]);
  return [south, west, north, east];
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = [
    { label: "B", factor: 1, decimals: 0 },
    { label: "KB", factor: 1024, decimals: 1 },
    { label: "MB", factor: 1024 ** 2, decimals: 1 },
    { label: "GB", factor: 1024 ** 3, decimals: 2 },
    { label: "TB", factor: 1024 ** 4, decimals: 2 },
    { label: "PB", factor: 1024 ** 5, decimals: 2 },
  ];
  let idx = 0;
  while (idx < units.length - 1 && bytes >= units[idx + 1].factor) {
    idx++;
  }
  let val = bytes / units[idx].factor;
  // Promote values like 1024*1024 - 1 that would otherwise round to "1024.0 KB"
  while (idx < units.length - 1 && Number(val.toFixed(units[idx].decimals)) >= 1024) {
    idx++;
    val = bytes / units[idx].factor;
  }
  return idx === 0
    ? `${Math.round(val)} B`
    : `${val.toFixed(units[idx].decimals)} ${units[idx].label}`;
}

export function formatByteRange(minBytes: number, maxBytes: number): string {
  const safeMin = Number.isFinite(minBytes) ? Math.max(0, minBytes) : 0;
  const safeMax = Number.isFinite(maxBytes) ? Math.max(0, maxBytes) : 0;
  const lo = Math.min(safeMin, safeMax);
  const hi = Math.max(safeMin, safeMax);
  if (hi <= 0) return "0 B";
  if (hi < 1024) {
    const a = Math.round(lo);
    const b = Math.round(hi);
    return a === b ? `~${b} B` : `~${a}–${b} B`;
  }
  const units = [
    { label: "PB", factor: 1024 ** 5, decimals: 2 },
    { label: "TB", factor: 1024 ** 4, decimals: 2 },
    { label: "GB", factor: 1024 ** 3, decimals: 1 },
    { label: "MB", factor: 1024 ** 2, decimals: 0 },
    { label: "KB", factor: 1024, decimals: 0 },
  ];
  const hiUnit = units.find((u) => hi >= u.factor);
  const loUnit = units.find((u) => lo >= u.factor);
  if (hiUnit && loUnit && hiUnit.label === loUnit.label) {
    const a = (lo / hiUnit.factor).toFixed(hiUnit.decimals);
    const b = (hi / hiUnit.factor).toFixed(hiUnit.decimals);
    return a === b ? `~${b} ${hiUnit.label}` : `~${a}–${b} ${hiUnit.label}`;
  }
  const loFmt = formatBytes(lo);
  const hiFmt = formatBytes(hi);
  return loFmt === hiFmt ? `~${hiFmt}` : `~${loFmt}–${hiFmt}`;
}

export function formatTransferSpeed(bps?: number | null): string {
  if (typeof bps !== "number" || !Number.isFinite(bps) || bps <= 0) return "";
  if (bps >= 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  if (bps >= 1024) return `${Math.round(bps / 1024)} KB/s`;
  return `${Math.round(bps)} B/s`;
}

export function formatEta(seconds?: number | null): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0) return "";
  const s = Math.round(seconds);
  if (s < 60) return `${s}s`;
  if (s < 3600) {
    const m = Math.floor(s / 60);
    const rem = s % 60;
    return `${m}m ${String(rem).padStart(2, "0")}s`;
  }
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `${h}h ${String(m).padStart(2, "0")}m`;
}

export function formatEtaClock(seconds?: number | null, nowMs = Date.now()): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds <= 0) return "";
  const target = new Date(nowMs + Math.round(seconds) * 1000);
  const hh = String(target.getHours()).padStart(2, "0");
  const mm = String(target.getMinutes()).padStart(2, "0");
  return `~${hh}:${mm}`;
}

export interface OutputSizeEstimate {
  irMinBytes: number;
  irMaxBytes: number;
  exportMinBytes: number;
  exportMaxBytes: number;
  totalMinBytes: number;
  totalMaxBytes: number;
  storageTier: "light" | "medium" | "heavy" | "massive";
}

/**
 * Empirically calibrated file-size estimator for both compiled IR project cache and final
 * exported mod archives across ETS2/ATS (.scs), glTF (.glb), BeamNG (.zip), Minecraft (.zip),
 * and Farming Simulator (.zip). Formats cleanly across MB, GB, and TB scales.
 */
export function estimateWorldOutputSizes(params: {
  plannedSectors: number;
  scale: ScaleMode;
  preset: "Fast" | "Balanced" | "Ultra";
  offlineDemo: boolean;
  pluginId: string;
  perfTier?: string;
  buildingBudget?: number;
  minecraftScale?: number;
}): OutputSizeEstimate {
  const MB = 1024 * 1024;
  const rawSectors = Number.isFinite(params.plannedSectors) ? Math.round(params.plannedSectors) : 0;
  if (rawSectors <= 0) {
    return {
      irMinBytes: 0,
      irMaxBytes: 0,
      exportMinBytes: 0,
      exportMaxBytes: 0,
      totalMinBytes: 0,
      totalMaxBytes: 0,
      storageTier: "light",
    };
  }
  const sectors = rawSectors;
  const div = getScaleFactor(params.scale);

  // 1. IR project cache on disk (rasters + Parquet vectors)
  const rasterMb =
    params.preset === "Ultra" ? 0.34 : params.preset === "Balanced" ? 0.19 : 0.09;
  const presetMult =
    params.preset === "Ultra" ? 1.35 : params.preset === "Balanced" ? 1.0 : 0.45;
  const scaleDensity =
    div <= 1 ? 1.0 : div <= 5 ? 0.72 : div <= 10 ? 0.52 : div <= 19 ? 0.38 : div <= 50 ? 0.25 : 0.16;

  let irPerTileMinMb: number;
  let irPerTileMaxMb: number;
  if (params.offlineDemo) {
    irPerTileMinMb = 0.02;
    irPerTileMaxMb = 0.06;
  } else {
    irPerTileMinMb = rasterMb + 0.55 * scaleDensity * presetMult;
    irPerTileMaxMb = rasterMb + 11.5 * scaleDensity * presetMult;
  }
  const irMinBytes = Math.round(sectors * irPerTileMinMb * MB);
  const irMaxBytes = Math.round(sectors * irPerTileMaxMb * MB);

  // 2. Final exported game mod size
  let exportMinMb: number;
  let exportMaxMb: number;
  if (params.pluginId === "scs") {
    const baseOverheadMb = params.offlineDemo ? 1.5 : 19.0;
    const tierMult =
      params.perfTier === "ultra-light"
        ? 0.55
        : params.perfTier === "high"
          ? 1.4
          : 1.0;
    const safeBudget =
      typeof params.buildingBudget === "number" && Number.isFinite(params.buildingBudget)
        ? params.buildingBudget
        : 1800;
    const bldMult = Math.max(0.35, Math.min(2.6, safeBudget / 1800));
    if (params.offlineDemo) {
      exportMinMb = baseOverheadMb + sectors * 0.45;
      exportMaxMb = baseOverheadMb + sectors * 1.4;
    } else {
      exportMinMb = baseOverheadMb + sectors * 2.2 * scaleDensity * tierMult * Math.sqrt(bldMult);
      exportMaxMb = baseOverheadMb + sectors * 31.0 * scaleDensity * tierMult * bldMult;
    }
  } else if (params.pluginId === "minecraft") {
    // Anvil .mca chunk size scales quadratically with inverse meters-per-block resolution
    const safeMc =
      typeof params.minecraftScale === "number" && Number.isFinite(params.minecraftScale)
        ? params.minecraftScale
        : 4;
    const mScale = Math.max(1, safeMc);
    const resMult = (4 / mScale) * (4 / mScale); // 1:4 -> 1x, 1:2 -> 4x, 1:1 -> 16x, 1:8 -> 0.25x
    exportMinMb = sectors * 7.5 * resMult;
    exportMaxMb = sectors * 22.0 * resMult;
  } else if (params.pluginId === "beamng") {
    exportMinMb = sectors * (params.offlineDemo ? 1.2 : 3.8 * presetMult);
    exportMaxMb = sectors * (params.offlineDemo ? 3.5 : 17.5 * presetMult);
  } else if (params.pluginId === "fs25") {
    exportMinMb = sectors * (params.offlineDemo ? 1.8 : 5.5 * presetMult);
    exportMaxMb = sectors * (params.offlineDemo ? 4.5 : 22.0 * presetMult);
  } else {
    // glTF / GLB
    exportMinMb = sectors * (params.offlineDemo ? 0.5 : 2.0 * presetMult);
    exportMaxMb = sectors * (params.offlineDemo ? 1.8 : 11.5 * presetMult);
  }

  const exportMinBytes = Math.round(exportMinMb * MB);
  const exportMaxBytes = Math.round(exportMaxMb * MB);
  const totalMinBytes = irMinBytes + exportMinBytes;
  const totalMaxBytes = irMaxBytes + exportMaxBytes;
  const GB = 1024 ** 3;
  const storageTier =
    totalMaxBytes >= 100 * GB
      ? "massive"
      : totalMaxBytes >= 15 * GB
        ? "heavy"
        : totalMaxBytes >= 1 * GB
          ? "medium"
          : "light";

  return {
    irMinBytes,
    irMaxBytes,
    exportMinBytes,
    exportMaxBytes,
    totalMinBytes,
    totalMaxBytes,
    storageTier,
  };
}

/** Parses WebSocket job frames that may be either plain strings or structured JSON progress objects. */
export function parseWsMessage(raw: string): {
  text: string;
  progress?: ProgressFrame;
} {
  const trimmed = raw.trim();
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed) as Partial<ProgressFrame>;
      if (
        parsed &&
        parsed.type === "progress" &&
        typeof parsed.message === "string"
      ) {
        return {
          text: parsed.message,
          progress: {
            type: "progress",
            project_id: parsed.project_id,
            stage: parsed.stage,
            current: typeof parsed.current === "number" ? parsed.current : undefined,
            total: typeof parsed.total === "number" ? parsed.total : undefined,
            pct:
              typeof parsed.pct === "number"
                ? Math.max(0, Math.min(100, parsed.pct))
                : undefined,
            message: parsed.message,
            downloaded_bytes:
              typeof parsed.downloaded_bytes === "number" ? parsed.downloaded_bytes : undefined,
            total_bytes:
              typeof parsed.total_bytes === "number" ? parsed.total_bytes : undefined,
            resumed_bytes:
              typeof parsed.resumed_bytes === "number" ? parsed.resumed_bytes : undefined,
            speed_bps:
              typeof parsed.speed_bps === "number" ? parsed.speed_bps : undefined,
            eta_seconds:
              typeof parsed.eta_seconds === "number" ? parsed.eta_seconds : undefined,
            active_streams:
              typeof parsed.active_streams === "number" ? parsed.active_streams : undefined,
            target_streams:
              typeof parsed.target_streams === "number" ? parsed.target_streams : undefined,
          },
        };
      }
    } catch {
      // fall through to plain text
    }
  }
  return { text: raw };
}

/** Matches backend `compute_grid_slice` so 2D Atlas grid previews built sectors faithfully. */
export function computeGridSlice(
  cols: number,
  rows: number,
  maxTiles: number
): [number, number] {
  const c = Math.max(1, cols);
  const r = Math.max(1, rows);
  const budget = Math.max(1, maxTiles);
  if (c * r <= budget) {
    return [c, r];
  }
  const aspect = c / r;
  let tc = Math.max(1, Math.min(Math.min(c, budget), Math.round(Math.sqrt(budget * aspect))));
  let tr = Math.max(1, Math.min(r, Math.floor(budget / tc)));
  if (tc < c && (tc + 1) * tr <= budget) {
    tc = Math.min(c, Math.floor(budget / tr));
  }
  if (tr < r && tc * (tr + 1) <= budget) {
    tr = Math.min(r, Math.floor(budget / tc));
  }
  return [Math.max(1, tc), Math.max(1, tr)];
}

/**
 * Computes pre-export building retention estimate given source buildings, built sectors,
 * and per-tile building budget (matching ScsMapBuilder.ResolveBuildingBudget).
 */
export function estimateBuildingRetention(
  sourceBuildings: number,
  tileCount: number,
  budgetPerTile: number
): { plannedCount: number; totalBudget: number; retentionPct: number; capped: boolean } {
  const tiles = Math.max(1, tileCount);
  const clampedBudget = Math.max(50, Math.min(10000, Math.round(budgetPerTile)));
  const totalBudget = clampedBudget * tiles;
  const source = Math.max(0, Math.round(sourceBuildings));
  if (source === 0) {
    return { plannedCount: 0, totalBudget, retentionPct: 100, capped: false };
  }
  const plannedCount = Math.min(source, totalBudget);
  const retentionPct = Math.round((plannedCount / source) * 1000) / 10;
  return {
    plannedCount,
    totalBudget,
    retentionPct,
    capped: source > totalBudget,
  };
}

export function defaultBuildingBudgetForTier(tier: string): number {
  switch (tier) {
    case "ultra-light":
      return 600;
    case "high":
      return 3500;
    case "ultra":
      return 6000;
    default:
      return 1800;
  }
}

export function formatCertificationLabel(
  status: ValidationReport["certification_status"]
): { text: string; cls: "playable" | "partial" | "unverified" | "failed" } {
  switch (status) {
    case "playable_certified":
      return { text: "Playable Certified", cls: "playable" };
    case "editor_validated":
      return { text: "Editor Validated · Drive Unverified", cls: "partial" };
    case "preview_loaded":
      return { text: "Preview Loaded · Editor Unverified", cls: "partial" };
    case "failed":
      return { text: "Validation Failed", cls: "failed" };
    default:
      return { text: "Static Only · Runtime Unverified", cls: "unverified" };
  }
}

export interface ValidationMetricPill {
  label: string;
  value: string;
  tone: "ok" | "warn" | "bad" | "neutral";
}

const VALID_CERT_STATUSES = new Set([
  "failed",
  "unverified_runtime",
  "preview_loaded",
  "editor_validated",
  "playable_certified",
]);
const VALID_LEVEL_STATUSES = new Set(["passed", "failed", "unverified"]);

/** Runtime schema guard for ValidationReport payloads so malformed receipts never crash Studio. */
export function parseValidationReport(raw: unknown): ValidationReport | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  if (
    typeof obj.certification_status !== "string" ||
    !VALID_CERT_STATUSES.has(obj.certification_status) ||
    !Array.isArray(obj.levels)
  ) {
    return null;
  }
  const levels = [];
  for (const item of obj.levels) {
    if (!item || typeof item !== "object") return null;
    const lv = item as Record<string, unknown>;
    if (
      typeof lv.id !== "string" ||
      typeof lv.label !== "string" ||
      typeof lv.status !== "string" ||
      !VALID_LEVEL_STATUSES.has(lv.status) ||
      typeof lv.detail !== "string"
    ) {
      return null;
    }
    levels.push({
      id: lv.id,
      label: lv.label,
      status: lv.status as "passed" | "failed" | "unverified",
      detail: lv.detail,
    });
  }
  const errors = Array.isArray(obj.errors)
    ? obj.errors.filter((x): x is string => typeof x === "string")
    : [];
  const warnings = Array.isArray(obj.warnings)
    ? obj.warnings.filter((x): x is string => typeof x === "string")
    : [];
  const metrics =
    obj.metrics && typeof obj.metrics === "object" && !Array.isArray(obj.metrics)
      ? (obj.metrics as Record<string, unknown>)
      : undefined;
  return {
    certification_status: obj.certification_status as ValidationReport["certification_status"],
    playable_certified: Boolean(obj.playable_certified),
    levels,
    errors,
    warnings,
    metrics,
  };
}

/** Extracts concise engineering telemetry badges from a ValidationReport metrics map. */
export function summarizeValidationMetrics(
  metrics?: Record<string, unknown>
): ValidationMetricPill[] {
  if (!metrics) return [];
  const pills: ValidationMetricPill[] = [];
  const num = (k: string): number | null => {
    const v = metrics[k];
    return typeof v === "number" && Number.isFinite(v) ? v : null;
  };

  const roads = num("serialized_road_count");
  const compPct = num("largest_component_road_pct");
  const compCount = num("connected_component_count");
  if (roads !== null) {
    const unified = compCount === 1 && (compPct === null || compPct >= 99.9);
    pills.push({
      label: "Road Graph",
      value:
        compPct !== null
          ? `${roads} · ${compPct}% unified`
          : `${roads} roads`,
      tone: unified ? "ok" : compPct !== null && compPct >= 90 ? "warn" : "bad",
    });
  }

  const roadWalls = num("surface_road_boundary_count");
  const prefabWalls = num("prefab_boundary_count");
  if (roadWalls !== null || prefabWalls !== null) {
    const totalWalls = (roadWalls ?? 0) + (prefabWalls ?? 0);
    pills.push({
      label: "Boundaries",
      value: totalWalls === 0 ? "0 walls" : `${totalWalls} wall(s)`,
      tone: totalWalls === 0 ? "ok" : "bad",
    });
  }

  const detached = num("detached_prefab_count");
  if (detached !== null) {
    pills.push({
      label: "Prefabs",
      value: detached === 0 ? "0 detached" : `${detached} detached`,
      tone: detached === 0 ? "ok" : "bad",
    });
  }

  const reachDepots = num("companies_reachable_from_garage");
  const totalDepots = num("total_company_depots");
  if (reachDepots !== null && totalDepots !== null) {
    pills.push({
      label: "Depots",
      value: `${reachDepots}/${totalDepots} reachable`,
      tone:
        totalDepots > 0 && reachDepots >= Math.min(2, totalDepots)
          ? "ok"
          : "warn",
    });
  }

  const spawnH = num("spawn_height_above_surface_m");
  if (spawnH !== null) {
    const grounded = spawnH >= -1 && spawnH <= 6;
    pills.push({
      label: "Spawn",
      value: `${spawnH >= 0 ? "+" : ""}${spawnH.toFixed(2)}m`,
      tone: grounded ? "ok" : "bad",
    });
  }

  const cornerMismatch = num("corner_terrain_col_mismatch_count");
  if (cornerMismatch !== null) {
    pills.push({
      label: "Corners",
      value: cornerMismatch === 0 ? "0 mismatches" : `${cornerMismatch} mismatch`,
      tone: cornerMismatch === 0 ? "ok" : "bad",
    });
  }

  const floatRoads = num("floating_road_count");
  const floatYards = num("floating_yard_count");
  if (floatRoads !== null || floatYards !== null) {
    const totalFloat = (floatRoads ?? 0) + (floatYards ?? 0);
    pills.push({
      label: "Terrain",
      value: totalFloat === 0 ? "0 floating" : `${totalFloat} floating`,
      tone: totalFloat === 0 ? "ok" : "warn",
    });
  }

  const uniqueModels = num("unique_model_count");
  if (uniqueModels !== null && uniqueModels > 0) {
    pills.push({
      label: "Diversity",
      value: `${uniqueModels} models`,
      tone: uniqueModels >= 20 ? "ok" : "neutral",
    });
  }

  const landmarks = num("landmark_model_count");
  if (landmarks !== null && landmarks > 0) {
    pills.push({
      label: "Landmarks",
      value: `${landmarks} iconic`,
      tone: "ok",
    });
  }

  const parks = num("park_area_count") ?? 0;
  const playgrounds = num("playground_prop_count") ?? 0;
  const splines = num("spline_detail_count") ?? 0;
  const footbridges = num("footbridge_count") ?? 0;
  const underpasses = num("walkway_tunnel_count") ?? 0;
  if (parks > 0 || playgrounds > 0 || splines > 0 || footbridges > 0 || underpasses > 0) {
    const parts: string[] = [];
    if (parks > 0) parts.push(`${parks} parks`);
    if (playgrounds > 0) parts.push(`${playgrounds} play`);
    if (splines > 0) parts.push(`${splines} walkways`);
    if (footbridges + underpasses > 0) parts.push(`${footbridges + underpasses} crossings`);
    pills.push({
      label: "Living City",
      value: parts.join(" · "),
      tone: "ok",
    });
  }

  const portals = num("tunnel_portal_count");
  if (portals !== null && portals > 0) {
    pills.push({
      label: "Portals",
      value: `${portals} tunnel`,
      tone: "ok",
    });
  }

  const procBld = num("procedural_building_count");
  const procBlocks = num("procedural_block_count");
  if (procBld !== null && procBld > 0) {
    pills.push({
      label: "Custom Homes",
      value:
        procBlocks !== null && procBlocks > 0
          ? `${procBld} in ${procBlocks} blocks`
          : `${procBld} exact 3D`,
      tone: "ok",
    });
  }

  const walkDraped = num("walk_path_segments_draped");
  if (walkDraped !== null && walkDraped > 0) {
    pills.push({
      label: "Walk Paths",
      value: `${walkDraped} draped`,
      tone: "ok",
    });
  }

  const zebras = num("zebra_crosswalk_count");
  if (zebras !== null && zebras > 0) {
    pills.push({
      label: "Crosswalks",
      value: `${zebras} zebra`,
      tone: "ok",
    });
  }

  const aprons = num("sidewalk_apron_count");
  if (aprons !== null && aprons > 0) {
    pills.push({
      label: "Sidewalks",
      value: `${aprons} curb aprons`,
      tone: "ok",
    });
  }

  const stepped = num("stepped_part_count");
  if (stepped !== null && stepped > 0) {
    pills.push({
      label: "3D Towers",
      value: `${stepped} tiers`,
      tone: "ok",
    });
  }

  const trees = num("boulevard_tree_count");
  if (trees !== null && trees > 0) {
    pills.push({
      label: "Trees",
      value: `${trees} street & park`,
      tone: "ok",
    });
  }

  const parkedCars = num("parked_car_count");
  if (parkedCars !== null && parkedCars > 0) {
    pills.push({
      label: "Parked Cars",
      value: `${parkedCars} curb`,
      tone: "ok",
    });
  }

  const neonSigns = num("neon_sign_count");
  const awnings = num("awning_count");
  if ((neonSigns !== null && neonSigns > 0) || (awnings !== null && awnings > 0)) {
    pills.push({
      label: "3D Streetlife",
      value: `${awnings ?? 0} awnings · ${neonSigns ?? 0} neon`,
      tone: "ok",
    });
  }

  const streetSigns = num("dynamic_street_sign_count");
  if (streetSigns !== null && streetSigns > 0) {
    pills.push({
      label: "Street Signs",
      value: `${streetSigns} live text`,
      tone: "ok",
    });
  }

  const movers = num("living_mover_count");
  if (movers !== null && movers > 0) {
    pills.push({
      label: "Living World",
      value: `${movers} movers`,
      tone: "ok",
    });
  }

  const seawalls = num("seawall_segment_count");
  if (seawalls !== null && seawalls > 0) {
    pills.push({
      label: "Seawalls",
      value: `${seawalls} quays`,
      tone: "ok",
    });
  }

  const iconicBridges = num("iconic_bridge_count");
  if (iconicBridges !== null && iconicBridges > 0) {
    pills.push({
      label: "3D Bridges",
      value: `${iconicBridges} iconic`,
      tone: "ok",
    });
  }

  const gantries = num("named_gantry_count") ?? num("highway_gantry_count");
  if (gantries !== null && gantries > 0) {
    const isNamed = (num("named_gantry_count") ?? 0) > 0;
    pills.push({
      label: isNamed ? "Named Gantries" : "Gantries",
      value: `${gantries} portals`,
      tone: "ok",
    });
  }

  const aerialTiles = num("aerial_ground_tiles");
  const aerialQuads = num("aerial_ground_quads");
  if (aerialTiles !== null && aerialTiles > 0) {
    pills.push({
      label: "Satellite Ground",
      value: `${aerialTiles} tile${aerialTiles === 1 ? "" : "s"}${aerialQuads ? ` · ${aerialQuads.toLocaleString()} quads` : ""}`,
      tone: "ok",
    });
  }

  const fascias = num("storefront_fascia_count");
  if (fascias !== null && fascias > 0) {
    pills.push({
      label: "Storefront Signs",
      value: `${fascias} lit`,
      tone: "ok",
    });
  }

  const turnArrows = num("turn_lane_arrow_count");
  if (turnArrows !== null && turnArrows > 0) {
    pills.push({
      label: "Turn Lanes",
      value: `${turnArrows} arrows`,
      tone: "ok",
    });
  }

  const tramSegs = num("tram_track_segments");
  if (tramSegs !== null && tramSegs > 0) {
    pills.push({
      label: "Tram Tracks",
      value: `${tramSegs} segs`,
      tone: "ok",
    });
  }

  const maxGrade = num("max_road_grade_pct");
  if (maxGrade !== null && maxGrade > 0) {
    pills.push({
      label: "Max Grade",
      value: `${maxGrade.toFixed(1)}%`,
      tone: maxGrade <= 14 ? "ok" : maxGrade <= 20 ? "warn" : "bad",
    });
  }

  const rawErrs = num("ets2_raw_error_count");
  const modErrs = num("ets2_mod_error_count");
  if (rawErrs !== null && modErrs !== null) {
    pills.push({
      label: "Log Errors",
      value: `${modErrs} mod · ${rawErrs} raw`,
      tone: modErrs === 0 ? "ok" : "bad",
    });
  }

  const pkgVer = metrics["package_version"];
  if (typeof pkgVer === "string" && pkgVer.length > 0) {
    pills.push({
      label: "Build",
      value: pkgVer,
      tone: "neutral",
    });
  }

  return pills;
}

/** Matches an incoming WebSocket progress frame against currently active UI operations. */
export function progressFrameMatchesActive(
  pid: string | undefined,
  activeBuildProjectId: string | null,
  downloadingPbfKey: string | null,
  updatingApp: boolean,
  activeDeltaFilename: string | null = null
): boolean {
  if (!pid) return true;
  if (pid === activeBuildProjectId) return true;
  if (
    downloadingPbfKey !== null &&
    (pid === `pbf_download:${downloadingPbfKey}` || pid === "pbf_download")
  ) {
    return true;
  }
  if (
    activeDeltaFilename !== null &&
    (pid === `pbf_delta:${activeDeltaFilename}` || pid === "pbf_delta")
  ) {
    return true;
  }
  if (pid === "app_update" && updatingApp) return true;
  return false;
}

/**
 * Decides whether a matched WebSocket progress frame should append a new Activity Log entry
 * (logging once when a stage begins and once upon reaching 100% completion, preventing spam).
 */
export function nextProgressLogDecision(
  prevStageKey: string | null,
  prevCompletedKey: string | null,
  pid: string | undefined,
  stage: string | undefined,
  pct: number | undefined
): { shouldLog: boolean; nextStageKey: string; nextCompletedKey: string | null } {
  const stageKey = `${pid ?? ""}:${stage ?? ""}`;
  if (stageKey !== prevStageKey) {
    return {
      shouldLog: true,
      nextStageKey: stageKey,
      nextCompletedKey: pct === 100 ? stageKey : null,
    };
  }
  if (pct === 100 && prevCompletedKey !== stageKey) {
    return {
      shouldLog: true,
      nextStageKey: stageKey,
      nextCompletedKey: stageKey,
    };
  }
  return {
    shouldLog: false,
    nextStageKey: stageKey,
    nextCompletedKey: prevCompletedKey,
  };
}

/** Extracts a ValidationReport from either `Validation` (C# VerifyResult) or `validation` payloads. */
export function extractPluginValidation(
  data: Record<string, unknown> | undefined | null
): ValidationReport | null {
  if (!data) return null;
  return parseValidationReport(data.Validation ?? data.validation);
}

/**
 * Determines the visual tone for a 1:19 Global Atlas combo status banner.
 * Only displays green `"ok"` when the action explicitly succeeded (`outcome === "ok"`)
 * AND the parsed validation report (if present) did not fail.
 */
export function resolveComboBannerTone(
  outcome: "ok" | "error" | null,
  validation: ValidationReport | null
): "ok" | "warn" {
  if (outcome !== "ok") return "warn";
  if (validation?.certification_status === "failed") return "warn";
  return "ok";
}

export interface CatalogFocusTransition {
  openedProjectId: null;
  activeCatalogSlug: string;
  scale: "OneToNineteen";
  maxTiles: number;
  fullCoverageMode: false;
  pbfPath: string;
  sourceKind: "pbf" | "live";
  offlineDemo: false;
  projectId: string;
}

/**
 * Computes the complete clean state transition when loading a curated 1:19 Global Atlas region.
 * Always clears any previously opened saved project (`openedProjectId = null`) and clears
 * incompatible PBF paths when the target region's extract is not cached locally.
 */
export function computeCatalogRegionFocusTransition(
  reg: {
    slug: string;
    name: string;
    bbox: [number, number, number, number];
    est_sectors_19: number;
    full_rect_sectors_19?: number;
    pbf_cached: boolean;
    pbf_local_path: string | null;
  },
  maxSectorBudget: number
): CatalogFocusTransition {
  const hasCachedPbf = Boolean(reg.pbf_cached && reg.pbf_local_path);
  return {
    openedProjectId: null,
    activeCatalogSlug: reg.slug,
    scale: "OneToNineteen",
    maxTiles: computeAtlas19BatchTileBudget(reg, maxSectorBudget),
    fullCoverageMode: false,
    pbfPath: hasCachedPbf ? reg.pbf_local_path! : "",
    sourceKind: hasCachedPbf ? "pbf" : "live",
    offlineDemo: false,
    projectId: slugify(reg.name, reg.bbox),
  };
}

/**
 * Projects a game-scoped view of `Atlas19StatusResponse` so switching ETS2 <-> ATS or
 * receiving a failed status refresh NEVER leaks another game's Active/Paused badges,
 * built-part counts, or action availability (NEW-P2-01).
 */
export function projectAtlas19PanelView<
  TPart,
  TSummary extends { built_part_count: number; active_part_count: number; core_ready: boolean },
  TCatalog extends {
    built: boolean;
    enabled: boolean;
    built_project_id: string | null;
    emitted_sector_count: number;
    archive_bytes: number;
  },
>(
  status: {
    game_target: string;
    summary: TSummary;
    parts: TPart[];
    catalog: TCatalog[];
  } | null,
  gameTarget: "ets2" | "ats"
): {
  statusMatchesGame: boolean;
  summary: TSummary | undefined;
  parts: TPart[];
  catalog: TCatalog[];
  navBuiltCount: number;
  hasActiveParts: boolean;
} {
  const statusMatchesGame = Boolean(status && status.game_target === gameTarget);
  if (!status || !statusMatchesGame) {
    const cleanCatalog = (status?.catalog ?? []).map((item) => ({
      ...item,
      built: false,
      enabled: false,
      built_project_id: null,
      emitted_sector_count: 0,
      archive_bytes: 0,
    }));
    return {
      statusMatchesGame: false,
      summary: undefined,
      parts: [],
      catalog: cleanCatalog,
      navBuiltCount: 0,
      hasActiveParts: false,
    };
  }
  return {
    statusMatchesGame: true,
    summary: status.summary,
    parts: status.parts,
    catalog: status.catalog,
    navBuiltCount: status.summary.built_part_count,
    hasActiveParts: status.summary.active_part_count > 0 && Boolean(status.summary.core_ready),
  };
}

/**
 * Selects the recommended Geofabrik/Planet PBF extract for the active map selection.
 * Prioritizes `activeCatalogPbfKey` when a curated 1:19 Global Atlas pack is active so
 * multi-country packs (e.g. Central Europe & Alps -> EUROPE) recommend their full-coverage
 * extract BEFORE building instead of a single constituent country (NEW-P2-02).
 */
export function resolvePreferredPbfExtract<T extends { key: string }>(params: {
  pbfCatalog: T[];
  activeCatalogPbfKey?: string | null;
  selectedPlaces: { id: string; name: string; scope: string; countryCode?: string }[];
  fallbackCountryCode?: string | null;
  continentKeyForName: (name?: string) => string | null;
  countryContinentForCode: (cc: string) => string | undefined;
}): T | null {
  const {
    pbfCatalog,
    activeCatalogPbfKey,
    selectedPlaces,
    fallbackCountryCode,
    continentKeyForName,
    countryContinentForCode,
  } = params;
  if (pbfCatalog.length === 0) return null;
  const byKey = new Map(pbfCatalog.map((e) => [e.key.toUpperCase(), e]));

  if (activeCatalogPbfKey) {
    const exact = byKey.get(activeCatalogPbfKey.toUpperCase());
    if (exact) return exact;
  }

  if (selectedPlaces.length === 1) {
    const p = selectedPlaces[0];
    if (p.id === "earth") return byKey.get("EARTH") ?? null;
    if (p.scope === "continent") {
      const ck = continentKeyForName(p.id) ?? continentKeyForName(p.name);
      if (ck && byKey.has(ck)) return byKey.get(ck)!;
    }
    if (p.countryCode) {
      const cc = p.countryCode.toUpperCase();
      const direct = byKey.get(cc === "UK" ? "GB" : cc);
      if (direct) return direct;
      const ck = continentKeyForName(countryContinentForCode(cc));
      if (ck && byKey.has(ck)) return byKey.get(ck)!;
    }
  }

  const contKeys = new Set<string>();
  for (const p of selectedPlaces) {
    if (p.id === "earth") return byKey.get("EARTH") ?? null;
    if (p.scope === "continent") {
      const ck = continentKeyForName(p.id) ?? continentKeyForName(p.name);
      if (ck) contKeys.add(ck);
    } else if (p.countryCode) {
      const ck = continentKeyForName(countryContinentForCode(p.countryCode));
      if (ck) contKeys.add(ck);
    }
  }
  if (contKeys.size === 1) {
    const only = Array.from(contKeys)[0];
    return byKey.get(only) ?? null;
  }
  if (contKeys.size > 1) {
    return byKey.get("EARTH") ?? null;
  }
  if (fallbackCountryCode) {
    const cc = fallbackCountryCode.toUpperCase();
    return byKey.get(cc === "UK" ? "GB" : cc) ?? null;
  }
  return null;
}

/**
 * Pure state transition when the user switches Data Source (`live` / `pbf` / `demo`) without
 * changing the geographic selection: clears `openedProjectId` for a fresh build key while
 * explicitly preserving `curatedLookupProjectId` so delayed Atlas status still reconciles
 * curated pre-build coverage warnings (P5-P2-01).
 */
export function computeDataSourceChangeTransition<T extends "live" | "pbf" | "demo">(
  next: T,
  currentCuratedLookupProjectId: string | null
): {
  openedProjectId: null;
  curatedLookupProjectId: string | null;
  sourceKind: T;
  offlineDemo: boolean;
} {
  return {
    openedProjectId: null,
    curatedLookupProjectId: currentCuratedLookupProjectId,
    sourceKind: next,
    offlineDemo: next === "demo",
  };
}

/**
 * Reconciles a reopened project's curated 1:19 Global Atlas identity whenever matching
 * game-scoped Atlas status arrives, while preserving previously retained identity across
 * transient status refresh failures and source-only transitions (P4-P2-01, P5-P2-01).
 */
export function reconcileCuratedProjectIdentity(params: {
  openedProjectId: string | null;
  curatedLookupProjectId?: string | null;
  fallbackProjectId?: string | null;
  gameTarget: string;
  atlas19Status: {
    game_target: string;
    parts: { project_id: string; catalog_slug?: string | null }[];
    catalog: { slug: string; name: string; pbf_key: string }[];
  } | null;
  currentSlug: string | null;
  currentPbfKey: string | null;
  currentName: string | null;
}): { slug: string | null; pbfKey: string | null; name: string | null } {
  const {
    openedProjectId,
    curatedLookupProjectId,
    fallbackProjectId,
    gameTarget,
    atlas19Status,
    currentSlug,
    currentPbfKey,
    currentName,
  } = params;
  const candidateIds = [openedProjectId, curatedLookupProjectId, fallbackProjectId].filter(
    (id): id is string => Boolean(id)
  );
  if (candidateIds.length === 0 || !atlas19Status || atlas19Status.game_target !== gameTarget) {
    return { slug: currentSlug, pbfKey: currentPbfKey, name: currentName };
  }
  const matchedPart = candidateIds
    .map((cid) => atlas19Status.parts.find((p) => p.project_id === cid && Boolean(p.catalog_slug)))
    .find((p) => Boolean(p));
  if (!matchedPart?.catalog_slug) {
    // Preserve curated identity if the user explicitly focused a catalog region whose part is not yet exported.
    if (currentSlug) {
      const cat = atlas19Status.catalog.find((c) => c.slug === currentSlug);
      return {
        slug: currentSlug,
        pbfKey: cat?.pbf_key ?? currentPbfKey,
        name: cat?.name ?? currentName,
      };
    }
    return { slug: currentSlug, pbfKey: currentPbfKey, name: currentName };
  }
  const matchedCatalog = atlas19Status.catalog.find((c) => c.slug === matchedPart.catalog_slug);
  return {
    slug: matchedPart.catalog_slug,
    pbfKey: matchedCatalog?.pbf_key ?? currentPbfKey,
    name: matchedCatalog?.name ?? currentName,
  };
}

/**
 * Checks BEFORE clicking Build World whether a manually typed or browsed local `.osm.pbf`
 * extract covers the full multi-country curated 1:19 Global Atlas region (P3-P2-05, P4-P2-01, P4-P2-02).
 */
export function checkCuratedPbfCoverageWarning(params: {
  activeCatalogName: string | null;
  activeCatalogPbfKey: string | null;
  pbfPath: string;
  pbfCatalog: {
    key: string;
    label: string;
    scope: string;
    url: string;
    canonical_filename?: string | null;
    local_path?: string | null;
  }[];
}): string | null {
  const { activeCatalogName, activeCatalogPbfKey, pbfPath, pbfCatalog } = params;
  const trimmed = pbfPath.trim();
  if (!activeCatalogPbfKey || !trimmed) return null;
  const reqKey = activeCatalogPbfKey.toUpperCase();
  const fname = trimmed.replace(/\\/g, "/").split("/").pop()?.toLowerCase() ?? "";
  if (!fname) return null;

  const reqSpec = pbfCatalog.find((e) => e.key.toUpperCase() === reqKey);
  if (!reqSpec) {
    // P4-P2-01: When the PBF catalog failed to load or lacks the curated requirement, surface an
    // explicit coverage-unverified warning instead of silently hiding the guard.
    const regionLabel = activeCatalogName || reqKey;
    return `Source coverage unverified: the extract catalog is currently unavailable to confirm whether "${fname}" covers "${regionLabel}" (recommended PBF: ${reqKey}). Verify full regional coverage before building.`;
  }
  if (reqSpec.scope !== "continent") return null;

  const matched = pbfCatalog.find((spec) => {
    const urlFname = spec.url.split("/").pop()?.toLowerCase() ?? "";
    const derivedCanonical = urlFname.endsWith("-latest.osm.pbf")
      ? `${urlFname.slice(0, -"-latest.osm.pbf".length)}.osm.pbf`
      : "";
    const canonicalFname = spec.canonical_filename?.toLowerCase() ?? derivedCanonical;
    const localFname = spec.local_path
      ? (spec.local_path.replace(/\\/g, "/").split("/").pop()?.toLowerCase() ?? "")
      : "";
    return (
      (urlFname !== "" && fname === urlFname) ||
      (canonicalFname !== "" && fname === canonicalFname) ||
      (localFname !== "" && fname === localFname)
    );
  });

  if (matched && (matched.key.toUpperCase() === "EARTH" || matched.key.toUpperCase() === reqKey)) {
    return null;
  }
  const regionLabel = activeCatalogName || reqSpec.label;
  const sourceLabel = matched ? `${matched.label} (${matched.key})` : `"${fname}"`;
  return `Partial source coverage: "${regionLabel}" spans multiple countries (recommended PBF: ${reqSpec.label} / ${reqSpec.key}), but the selected file is ${sourceLabel}. Download ${reqSpec.key} or Planet Earth before building for 100% regional coverage.`;
}

/**
 * Maps the user's current Atlas selection (Planet Earth, continent, or country) into an
 * immediate, actionable 1:19 Multi-Part filter & pack pre-selection when clicking
 * "Keep 1:19 (Multi-Part)" (v0.16.0).
 */
export function atlas19BatchProjectId(slug: string): string {
  const clean = slug
    .toLowerCase()
    .replace(/[^a-z0-9_]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 32);
  return `atlas19_batch_${clean || "part"}`;
}

export function computeAtlas19BatchTileBudget(
  reg: {
    bbox: [number, number, number, number];
    est_sectors_19: number;
    full_rect_sectors_19?: number;
  },
  maxBudget = 4096
): number {
  if (typeof reg.full_rect_sectors_19 === "number" && reg.full_rect_sectors_19 > 0) {
    return Math.min(maxBudget, Math.max(1, Math.round(reg.full_rect_sectors_19)));
  }
  // Projection-aware fallback matching `compute_bbox_projected_grid` (`wf-ir/src/projection.rs`)!
  const [rawS, rawW, rawN, rawE] = reg.bbox;
  const s = Math.max(-85, Math.min(85, rawS));
  const n = Math.max(s, Math.min(85, rawN));
  const w = Math.max(-180, Math.min(180, rawW));
  const e = Math.max(w, Math.min(180, rawE));
  const spanLon = Math.abs(e - w);
  const tileSpanM = 4000 * 19;
  if (spanLon > 12 || Math.abs(s) > 83) {
    const WGS84_A = 6378137.0;
    const rad = Math.PI / 180;
    const webScale = spanLon > 90 ? 1.0 : Math.max(0.1, Math.cos(s * rad));
    const dx = WGS84_A * (e - w) * rad * webScale;
    const wy0 = WGS84_A * Math.log(Math.tan(Math.PI / 4 + (s * rad) / 2));
    const wy1 = WGS84_A * Math.log(Math.tan(Math.PI / 4 + (n * rad) / 2));
    const dy = (wy1 - wy0) * webScale;
    const cols = Math.max(1, Math.ceil(Math.max(0, dx) / tileSpanM));
    const rows = Math.max(1, Math.ceil(Math.max(0, dy) / tileSpanM));
    return Math.min(maxBudget, Math.max(1, cols * rows));
  }
  const latMid = (s + n) * 0.5;
  const widthM = (spanLon * 111_320 * Math.max(0.1, Math.cos((latMid * Math.PI) / 180))) / 19;
  const heightM = (Math.abs(n - s) * 111_320) / 19;
  const cols = Math.max(1, Math.ceil(widthM / 4000));
  const rows = Math.max(1, Math.ceil(heightM / 4000));
  return Math.min(maxBudget, Math.max(1, cols * rows));
}

export function shouldAutoInstallAtlas19Batch(opts: {
  autoInstall: boolean;
  requestedCount: number;
  completed: number;
  failed: number;
  cancelled: boolean;
  stoppedEarly: boolean;
  coreFresh: boolean;
}): boolean {
  return (
    opts.autoInstall &&
    opts.requestedCount > 0 &&
    opts.completed === opts.requestedCount &&
    opts.failed === 0 &&
    !opts.cancelled &&
    !opts.stoppedEarly &&
    opts.coreFresh
  );
}

/**
 * Pure batch-plan evaluator shared by `handleRunAtlas19Batch` and orchestration unit tests:
 * guarantees mixed-ready selections (`ready.length < requestedCount`) NEVER auto-install (P1-05)
 * and unconfirmed Core recovery ALWAYS flags an explicit error instead of claiming success (P2-02).
 */
export function evaluateAtlas19BatchCompletion(params: {
  autoInstall: boolean;
  requestedCount: number;
  readyCount: number;
  completed: number;
  failed: number;
  cancelled: boolean;
  stoppedEarly: boolean;
  coreConfirmedFresh: boolean;
}): {
  skippedUnavailable: number;
  allowAutoInstall: boolean;
  coreUnconfirmedError: string | null;
} {
  const skippedUnavailable = Math.max(0, params.requestedCount - params.readyCount);
  const allowAutoInstall =
    skippedUnavailable === 0 &&
    shouldAutoInstallAtlas19Batch({
      autoInstall: params.autoInstall,
      requestedCount: params.requestedCount,
      completed: params.completed,
      failed: params.failed,
      cancelled: params.cancelled,
      stoppedEarly: params.stoppedEarly,
      coreFresh: params.coreConfirmedFresh,
    });
  const coreUnconfirmedError =
    params.completed > 0 && !params.coreConfirmedFresh
      ? "Shared Core freshness could not be confirmed — click Rebuild Shared Core before verifying or installing."
      : null;
  return { skippedUnavailable, allowAutoInstall, coreUnconfirmedError };
}

/**
 * Formats the final 1:19 batch status message deriving every Core-readiness statement directly
 * from `coreConfirmedFresh` and `completed`, so zero-export cancellation NEVER falsely claims
 * shared Core readiness (Pass-3 P2-07).
 */
export function formatAtlas19BatchCompletionMessage(params: {
  gameTarget: string;
  requestedCount: number;
  completed: number;
  failed: number;
  skippedUnavailable: number;
  stoppedEarly: boolean;
  allowAutoInstall: boolean;
  coreConfirmedFresh: boolean;
  errors: string[];
}): { outcome: "ok" | "error"; message: string } {
  const {
    gameTarget,
    requestedCount,
    completed,
    failed,
    skippedUnavailable,
    stoppedEarly,
    allowAutoInstall,
    coreConfirmedFresh,
    errors,
  } = params;
  if (errors.length > 0) {
    return {
      outcome: "error",
      message: `1:19 batch finished with ${completed} succeeded, ${failed} failed (auto-install skipped): ${errors[0]}`,
    };
  }
  if (skippedUnavailable > 0) {
    return {
      outcome: "ok",
      message: `1:19 batch finished (${completed}/${requestedCount} built, ${skippedUnavailable} skipped without local PBF; auto-install skipped).`,
    };
  }
  if (stoppedEarly) {
    if (completed === 0) {
      return {
        outcome: "ok",
        message: `1:19 batch stopped before exporting any parts (0/${requestedCount} exported).`,
      };
    }
    const coreNote = coreConfirmedFresh
      ? "shared Core confirmed ready — click Install + Career when ready"
      : "click Rebuild Shared Core before verifying or installing";
    return {
      outcome: "ok",
      message: `1:19 batch stopped (${completed}/${requestedCount} part${
        completed === 1 ? "" : "s"
      } exported, ${coreNote}).`,
    };
  }
  return {
    outcome: "ok",
    message: `1:19 batch complete: ${completed}/${requestedCount} full-coverage part${
      completed === 1 ? "" : "s"
    } exported to /map/wf_earth19.mbd${
      allowAutoInstall ? ` and installed to ${gameTarget.toUpperCase()}` : ""
    }.`,
  };
}

export function resolveAtlas19QuickIntent(params: {
  placeName: string;
  placeScope: string;
  countryCode?: string | null;
  parent?: string | null;
  placeBbox?: [number, number, number, number] | null;
  catalog: {
    slug: string;
    name: string;
    continent: string;
    bbox?: [number, number, number, number];
    country_codes: string[];
    built: boolean;
  }[];
}): { continentFilter: string; selectedSlugs: string[]; summaryLabel: string } {
  const { placeName, placeScope, countryCode, parent, placeBbox, catalog } = params;
  if (catalog.length === 0) {
    return { continentFilter: "All", selectedSlugs: [], summaryLabel: "1:19 Global Atlas" };
  }
  const lowName = placeName.trim().toLowerCase();
  const knownContinents = [
    "Europe",
    "Asia",
    "Africa",
    "North America",
    "South America",
    "Oceania",
  ];
  const matchedCont = knownContinents.find(
    (c) => c.toLowerCase() === lowName || (parent && parent.toLowerCase() === c.toLowerCase())
  );

  if (lowName.includes("earth") || lowName.includes("planet")) {
    const unbuilt = catalog.filter((c) => !c.built).map((c) => c.slug);
    const chosen = unbuilt.length > 0 ? unbuilt : catalog.map((c) => c.slug);
    return {
      continentFilter: "All",
      selectedSlugs: chosen,
      summaryLabel: `All ${chosen.length} Earth 1:19 Packs`,
    };
  }

  if (placeScope === "continent" && matchedCont) {
    const inCont = catalog.filter((c) => c.continent === matchedCont);
    const unbuilt = inCont.filter((c) => !c.built).map((c) => c.slug);
    const chosen = unbuilt.length > 0 ? unbuilt : inCont.map((c) => c.slug);
    return {
      continentFilter: matchedCont,
      selectedSlugs: chosen,
      summaryLabel: `${matchedCont} (${chosen.length} 1:19 pack${chosen.length === 1 ? "" : "s"})`,
    };
  }

  if (countryCode) {
    const cc = countryCode.toUpperCase() === "UK" ? "GB" : countryCode.toUpperCase();
    const matching = catalog.filter((c) =>
      c.country_codes.some((code) => code.toUpperCase() === cc)
    );
    if (matching.length > 0) {
      const primaryCont = matching[0].continent;
      const allSameCont = matching.every((m) => m.continent === primaryCont);
      return {
        continentFilter: allSameCont ? primaryCont : "All",
        selectedSlugs: matching.map((m) => m.slug),
        summaryLabel:
          matching.length === 1
            ? matching[0].name
            : `${placeName} (${matching.length} 1:19 packs)`,
      };
    }
  }

  // P2-05: Restrict continent-wide selection strictly to `placeScope === "continent"` so an
  // unmatched country/city with `parent: "Africa"` falls through to geographic bbox matching first!
  if (placeBbox) {
    const [ps, pw, pn, pe] = placeBbox;
    const overlapping = catalog.filter((c) => {
      if (!c.bbox) return false;
      const [cs, cw, cn, ce] = c.bbox;
      return ps <= cn && pn >= cs && pw <= ce && pe >= cw;
    });
    if (overlapping.length > 0) {
      const primaryCont = overlapping[0].continent;
      const allSameCont = overlapping.every((m) => m.continent === primaryCont);
      return {
        continentFilter: allSameCont ? primaryCont : "All",
        selectedSlugs: overlapping.map((m) => m.slug),
        summaryLabel:
          overlapping.length === 1
            ? overlapping[0].name
            : `${placeName} (${overlapping.length} overlapping 1:19 packs)`,
      };
    }
  }

  return {
    continentFilter: "All",
    selectedSlugs: [],
    summaryLabel: "Select 1:19 packs below",
  };
}

export function computeAtlas19BatchSummary(
  catalog: {
    slug: string;
    pbf_key: string;
    pbf_cached: boolean;
    pbf_source_key?: string | null;
    est_sectors_19: number;
    est_archive_mb: number;
  }[],
  selectedSlugs: string[]
): {
  count: number;
  readyCount: number;
  missingPbfKeys: string[];
  totalSectors: number;
  totalArchiveBytes: number;
  usesPlanetPbf: boolean;
} {
  const chosenSet = new Set(selectedSlugs);
  let count = 0;
  let readyCount = 0;
  let totalSectors = 0;
  let totalArchiveBytes = 0;
  let usesPlanetPbf = false;
  const missingSet = new Set<string>();
  for (const reg of catalog) {
    if (!chosenSet.has(reg.slug)) continue;
    count++;
    totalSectors += reg.est_sectors_19;
    totalArchiveBytes += reg.est_archive_mb * 1024 * 1024;
    if (reg.pbf_cached) {
      readyCount++;
      if (reg.pbf_source_key === "EARTH") usesPlanetPbf = true;
    } else {
      missingSet.add(reg.pbf_key);
    }
  }
  return {
    count,
    readyCount,
    missingPbfKeys: [...missingSet],
    totalSectors,
    totalArchiveBytes,
    usesPlanetPbf,
  };
}

/** Platform-aware local PBF path comparator (case-insensitive on Windows, case-sensitive on POSIX, P2-04). */
export function isSameLocalPath(
  a: string | null | undefined,
  b: string | null | undefined,
  caseInsensitive = true
): boolean {
  const ta = (a ?? "").trim();
  const tb = (b ?? "").trim();
  if (!ta || !tb) return false;
  if (caseInsensitive) {
    return ta.replace(/\\/g, "/").toLowerCase() === tb.replace(/\\/g, "/").toLowerCase();
  }
  return ta === tb;
}

/** Formats a replication cadence identifier (`day` | `hour` | `minute`) as an adjective (P2-05). */
export function formatReplicationCadence(cadence?: string | null): string {
  switch ((cadence ?? "").toLowerCase()) {
    case "minute":
      return "minutely";
    case "hour":
      return "hourly";
    default:
      return "daily";
  }
}

/**
 * Computes a canonical generation token binding build/export freshness to the active base PBF +
 * delta overlay (P1-04 / P2-03). Prefers the server-computed cryptographic `pbf_generation_key`
 * (identical across settings cache, delta checks, and saved builds), and falls back consistently
 * without including base sequence numbers when no overlay is active.
 */
export function computePbfGenerationKey(
  cached: {
    bytes: number;
    base_timestamp_unix: number | null;
    delta_active: boolean;
    delta_sequence: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  } | null,
  check: {
    base_bytes: number;
    base_timestamp_unix?: number | null;
    delta_active: boolean;
    local_sequence?: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  } | null
): string {
  const serverKey = check?.pbf_generation_key ?? cached?.pbf_generation_key;
  if (serverKey) return serverKey;
  if (check) {
    const overlaySeq = check.delta_active ? (check.local_sequence ?? 0) : 0;
    const overlayBytes = check.delta_active ? check.delta_bytes : 0;
    return `${check.base_bytes}:${check.base_timestamp_unix ?? 0}:${check.delta_active ? 1 : 0}:${overlaySeq}:${overlayBytes}`;
  }
  if (cached) {
    const overlaySeq = cached.delta_active ? (cached.delta_sequence ?? 0) : 0;
    const overlayBytes = cached.delta_active ? cached.delta_bytes : 0;
    return `${cached.bytes}:${cached.base_timestamp_unix ?? 0}:${cached.delta_active ? 1 : 0}:${overlaySeq}:${overlayBytes}`;
  }
  return "none";
}

/**
 * Reconciles an existing `deltaCheckResult` against freshly loaded `cached_pbfs` metadata (P4-03):
 * discards any superseded delta check whenever the on-disk file is missing or its generation key
 * changed (e.g. modified/updated by another process or a fresh build), preventing stale check data
 * from overriding refreshed cache metadata.
 */
export function reconcileDeltaCheckWithCachedPbfs<
  TCached extends {
    path: string;
    exists: boolean;
    bytes: number;
    base_timestamp_unix: number | null;
    delta_active: boolean;
    delta_sequence: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  },
  TCheck extends {
    path: string;
    base_bytes: number;
    base_timestamp_unix?: number | null;
    delta_active: boolean;
    local_sequence?: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  },
>(
  prevCheck: TCheck | null,
  cachedPbfs: TCached[],
  caseInsensitive: boolean
): TCheck | null {
  if (!prevCheck) return null;
  const matched = cachedPbfs.find((e) =>
    isSameLocalPath(e.path, prevCheck.path, caseInsensitive)
  );
  if (!matched) return prevCheck;
  if (!matched.exists) return null;
  const cachedKey = computePbfGenerationKey(matched, null);
  const checkKey = computePbfGenerationKey(null, prevCheck);
  if (cachedKey !== "none" && checkKey !== "none" && cachedKey !== checkKey) {
    return null;
  }
  return prevCheck;
}

/**
 * Guards async `checkPbfDelta` completions against racing with fresher settings/cache updates
 * (P5-01 / P6-01 / P6-03):
 * - If a cached entry was previously `exists: false` and the check succeeded on disk, accept it,
 *   invalidate stale freshness, and refresh settings so `exists` recovers to `true` (P6-03).
 * - If the check generation disagrees with live cached metadata, ALWAYS invalidate build/export
 *   freshness AND trigger authoritative settings reconciliation (rejecting ambiguous completions
 *   when settings refreshed during the check, or accepting when the check discovered an external
 *   change within the same epoch) (P6-01).
 */
export function shouldAcceptDeltaCheckCompletion<
  TCached extends {
    path: string;
    exists: boolean;
    bytes: number;
    base_timestamp_unix: number | null;
    delta_active: boolean;
    delta_sequence: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  },
  TCheck extends {
    path: string;
    base_bytes: number;
    base_timestamp_unix?: number | null;
    delta_active: boolean;
    local_sequence?: number | null;
    delta_bytes: number;
    pbf_generation_key?: string | null;
  },
>(
  check: TCheck,
  liveCachedPbfs: TCached[],
  caseInsensitive: boolean,
  checkStartSettingsEpoch: number,
  currentSettingsEpoch: number
): { accept: boolean; invalidateFreshness: boolean; needsSettingsRefresh: boolean } {
  const liveEntry = liveCachedPbfs.find((e) =>
    isSameLocalPath(e.path, check.path, caseInsensitive)
  );
  if (!liveEntry) {
    return { accept: true, invalidateFreshness: false, needsSettingsRefresh: true };
  }
  if (!liveEntry.exists) {
    // P6-03: File was restored externally after previously being marked missing -> recover via refresh!
    return { accept: true, invalidateFreshness: true, needsSettingsRefresh: true };
  }
  const liveKey = computePbfGenerationKey(liveEntry, null);
  const checkKey = computePbfGenerationKey(null, check);
  if (liveKey !== "none" && checkKey !== "none" && liveKey !== checkKey) {
    if (currentSettingsEpoch > checkStartSettingsEpoch) {
      // P6-01: Ambiguous mismatch (settings snapshot arrived mid-check — may have been unchanged A
      // while check discovered B, or check was stale A while settings observed B). Reject check,
      // block stale freshness immediately, and reconcile authoritatively!
      return { accept: false, invalidateFreshness: true, needsSettingsRefresh: true };
    }
    return { accept: true, invalidateFreshness: true, needsSettingsRefresh: true };
  }
  return { accept: true, invalidateFreshness: false, needsSettingsRefresh: false };
}

/** Formats a Unix timestamp (seconds) as a compact UTC date string (`YYYY-MM-DD`). */
export function formatUnixDateShort(unixSec?: number | null): string | null {
  if (typeof unixSec !== "number" || !Number.isFinite(unixSec) || unixSec <= 0) return null;
  const d = new Date(unixSec * 1000);
  if (Number.isNaN(d.getTime())) return null;
  return d.toISOString().slice(0, 10);
}

/**
 * Pure startup hydration resolver for `GET /api/app/settings` (v0.17.0):
 * restores the user's saved Local `.osm.pbf` path, auto-detects cached `pbf_cache/*.osm.pbf`
 * (including `planet-latest.osm.pbf`) after an upgrade or fresh install, and preserves
 * explicit Demo/Live preferences without losing the remembered PBF path.
 */
export function resolveStartupPbfHydration(resp: {
  settings: {
    default_pbf_path: string | null;
    preferred_source_kind: "live" | "pbf" | "demo";
    pbf_streams: number;
    game_target: "ets2" | "ats";
    theme: "dark" | "light";
    atlas19_auto_install_by_game: Record<string, boolean>;
  };
  effective_pbf_path: string | null;
  saved_pbf_missing: boolean;
}): {
  pbfPath: string;
  sourceKind: "live" | "pbf" | "demo";
  offlineDemo: boolean;
  pbfStreams: number;
  gameTarget: "ets2" | "ats";
  theme: "dark" | "light";
  atlas19AutoInstallByGame: Record<"ets2" | "ats", boolean>;
  notice: string | null;
} {
  const eff = resp.effective_pbf_path?.trim() ?? "";
  let sourceKind: "live" | "pbf" | "demo" = resp.settings.preferred_source_kind;
  if (sourceKind === "pbf" && !eff) {
    sourceKind = "live";
  } else if (
    sourceKind === "live" &&
    !resp.settings.default_pbf_path &&
    eff.length > 0
  ) {
    sourceKind = "pbf";
  }
  const fname = eff ? (eff.replace(/\\/g, "/").split("/").pop() ?? eff) : "";
  let notice: string | null = null;
  if (resp.saved_pbf_missing && eff) {
    notice = `Previous saved .osm.pbf was not found; auto-switched to cached ${fname}.`;
  } else if (resp.saved_pbf_missing && !eff) {
    notice = "Previous saved .osm.pbf was moved or deleted — pick a file or click 1-Click Latest.";
  } else if (!resp.settings.default_pbf_path && eff) {
    notice = `Auto-detected local .osm.pbf: ${fname}`;
  }
  return {
    pbfPath: eff,
    sourceKind,
    offlineDemo: sourceKind === "demo",
    pbfStreams: [0, 4, 8, 16, 32, 64, 100].includes(resp.settings.pbf_streams)
      ? resp.settings.pbf_streams
      : 0,
    gameTarget: resp.settings.game_target === "ats" ? "ats" : "ets2",
    theme: resp.settings.theme === "light" ? "light" : "dark",
    atlas19AutoInstallByGame: {
      ets2: resp.settings.atlas19_auto_install_by_game?.ets2 ?? true,
      ats: resp.settings.atlas19_auto_install_by_game?.ats ?? true,
    },
    notice,
  };
}

/** Formats concise status summary, lag breakdown, and what is outdated for the Local PBF Delta card (P2-05). */
export function resolveDeltaStatusBadge(
  cached: {
    base_timestamp_unix: number | null;
    replication_supported: boolean;
    cadence?: string | null;
    delta_active: boolean;
    delta_timestamp_unix: number | null;
    delta_applied_diffs: number;
    delta_bytes: number;
  } | null,
  check: {
    supported: boolean;
    reason?: string | null;
    cadence?: string | null;
    base_bytes?: number;
    pending_diffs: number;
    behind_hours?: number | null;
    outdated_summary?: string | null;
    est_download_mb: number;
    delta_active: boolean;
    delta_bytes: number;
    applied_diffs_total: number;
    recommend_full_refresh: boolean;
    local_timestamp_unix?: number | null;
    remote_timestamp_unix?: number | null;
  } | null
): {
  tone: "ok" | "accent" | "warn" | "muted";
  headline: string;
  detail: string;
} {
  if (check) {
    const noun = formatReplicationCadence(check.cadence);
    if (!check.supported) {
      return {
        tone: "muted",
        headline: "Incremental diffs unavailable",
        detail:
          check.outdated_summary ??
          check.reason ??
          "Use Planet or Geofabrik extracts for 1-click incremental .osc.gz updates.",
      };
    }
    if (check.recommend_full_refresh) {
      return {
        tone: "warn",
        headline: `${check.pending_diffs} ${noun} diffs behind — Full Redownload recommended`,
        detail:
          check.outdated_summary ??
          check.reason ??
          "Too many diffs accumulated; refresh the base .osm.pbf snapshot.",
      };
    }
    if (check.pending_diffs > 0) {
      const mb = Math.max(1, check.est_download_mb);
      const baseNote =
        typeof check.base_bytes === "number" && check.base_bytes > 0
          ? ` vs ${formatBytes(check.base_bytes)} full`
          : "";
      const lagTag =
        typeof check.behind_hours === "number" && check.behind_hours >= 24
          ? `${Math.floor(check.behind_hours / 24)}d behind · `
          : typeof check.behind_hours === "number" && check.behind_hours >= 1
            ? `${check.behind_hours}h behind · `
            : "";
      return {
        tone: "accent",
        headline: `${lagTag}${check.pending_diffs} ${noun} diff${check.pending_diffs === 1 ? "" : "s"} (~${mb} MB${baseNote})`,
        detail:
          check.outdated_summary ??
          `Incremental .osc.gz overlay keeps your base .osm.pbf untouched (skip full redownload).`,
      };
    }
    const syncedDate = formatUnixDateShort(check.local_timestamp_unix);
    return {
      tone: "ok",
      headline: check.delta_active
        ? `Up to date (+${check.applied_diffs_total} ${noun} diff${check.applied_diffs_total === 1 ? "" : "s"})`
        : "Base .osm.pbf is up to date",
      detail:
        check.outdated_summary ??
        (syncedDate ? `Synced through ${syncedDate}` : "No pending OSM diffs upstream."),
    };
  }
  if (cached?.delta_active) {
    const noun = formatReplicationCadence(cached.cadence);
    const dt = formatUnixDateShort(cached.delta_timestamp_unix);
    return {
      tone: "ok",
      headline: `Delta active (+${cached.delta_applied_diffs} ${noun} diff${cached.delta_applied_diffs === 1 ? "" : "s"})`,
      detail: dt
        ? `Synced through ${dt} · ${formatBytes(cached.delta_bytes)} verified overlay`
        : `${formatBytes(cached.delta_bytes)} verified overlay`,
    };
  }
  if (cached && cached.replication_supported) {
    const noun = formatReplicationCadence(cached.cadence);
    const baseDt = formatUnixDateShort(cached.base_timestamp_unix);
    return {
      tone: "muted",
      headline: baseDt ? `Base snapshot: ${baseDt}` : `Incremental ${noun} diffs ready`,
      detail: `Click Check Diffs to see how many ${noun} OSM updates (roads, buildings, places) are missing.`,
    };
  }
  return {
    tone: "muted",
    headline: "Incremental OSM Delta (.osc.gz)",
    detail: "Pull recent OSM road, building & place changes without re-downloading the full .osm.pbf.",
  };
}

/** Deterministic build-freshness fingerprint covering region, source, generation, and non-commercial imagery consent (P1-01). */
export function makeBuildKey(
  projectId: string,
  bbox: [number, number, number, number],
  scale: ScaleMode,
  preset: DataPreset,
  maxTiles: number,
  offlineDemo: boolean,
  effectivePbfPath: string,
  homePin: { lat: number; lon: number; label: string } | null,
  routePoints: [number, number][] | null = null,
  hasBoundary = false,
  clipToBoundary = true,
  boundaryFp = "none",
  anchor: [number, number] | null = null,
  pbfGenKey = "none",
  includeNonCommercial = false
): string {
  return JSON.stringify([
    projectId,
    bbox,
    anchor ? [Number(anchor[0].toFixed(4)), Number(anchor[1].toFixed(4))] : null,
    scale,
    preset,
    maxTiles,
    offlineDemo,
    effectivePbfPath,
    pbfGenKey,
    homePin ? [homePin.lat, homePin.lon, homePin.label] : null,
    routePoints && routePoints.length >= 2
      ? shortHash(
          routePoints.map(([a, b]) => `${a.toFixed(5)},${b.toFixed(5)}`).join(";")
        )
      : null,
    hasBoundary ? (clipToBoundary ? `clip:${boundaryFp}` : `noclip:${boundaryFp}`) : "box",
    Boolean(includeNonCommercial),
  ]);
}
