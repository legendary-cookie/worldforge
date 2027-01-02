import assert from "node:assert/strict";
import test from "node:test";
import {
  computeGridSlice,
  defaultBuildingBudgetForTier,
  estimateBuildingRetention,
  formatBytes,
  formatCertificationLabel,
  formatCustomPlaceName,
  normalizeBbox,
  parseValidationReport,
  parseWsMessage,
  scaleAwareClickBbox,
  slugify,
  summarizeValidationMetrics,
} from "../src/utils.ts";
import {
  ATLAS_PLACES,
  computeSectorGrid,
  mergePlaceBboxes,
  scaleDivisor,
} from "../src/data/atlas.ts";
import {
  MAX_SECTOR_BUDGET,
  boundaryFingerprint,
  computePolygonSectorPlan,
  findCountryAtPoint,
  getContinentBoundary,
  getCountryBoundary,
  getCountryBoundaryById,
  makeLocalProjector,
  recommendFullCoverageScale,
} from "../src/data/worldBoundaries.ts";

test("slugify prevents collisions and preserves coordinate sign letters", () => {
  const north = formatCustomPlaceName(47.37, 8.54);
  const south = formatCustomPlaceName(-47.37, -8.54);
  assert.notEqual(north, south);
  assert.ok(north.includes("N") && north.includes("E"));
  assert.ok(south.includes("S") && south.includes("W"));

  const s1 = slugify(north, [47.35, 8.52, 47.39, 8.56]);
  const s2 = slugify(south, [-47.39, -8.56, -47.35, -8.52]);
  assert.notEqual(s1, s2);

  // Same name with different bboxes must produce distinct slugs
  const a = slugify("Springfield", [39.7, -89.7, 39.8, -89.6]);
  const b = slugify("Springfield", [42.0, -72.6, 42.1, -72.5]);
  assert.notEqual(a, b);
});

test("computeSectorGrid and computeGridSlice match backend budget rules", () => {
  const ch = computeSectorGrid([45.82, 5.96, 47.81, 10.49], "OneToFive");
  assert.ok(ch.cols >= 1 && ch.rows >= 1);
  assert.equal(ch.totalSectors, ch.cols * ch.rows);

  assert.deepEqual(computeGridSlice(1, 8, 4), [1, 4]);
  assert.deepEqual(computeGridSlice(8, 1, 4), [4, 1]);
  assert.deepEqual(computeGridSlice(10, 10, 4), [2, 2]);
  assert.deepEqual(computeGridSlice(2, 3, 16), [2, 3]);
});

test("mergePlaceBboxes merges extents and collects unique country codes", () => {
  const merged = mergePlaceBboxes([
    {
      id: "de",
      name: "Germany",
      scope: "country",
      countryCode: "DE",
      areaKm2: 357588,
      recommendedScale: "OneToTen",
      bbox: [47.27, 5.87, 55.06, 15.04],
      center: [51.16, 10.45],
    },
    {
      id: "fr",
      name: "France",
      scope: "country",
      countryCode: "FR",
      areaKm2: 551695,
      recommendedScale: "OneToTen",
      bbox: [41.33, -5.14, 51.09, 9.56],
      center: [46.23, 2.21],
    },
  ]);
  assert.deepEqual(merged.bbox, [41.33, -5.14, 55.06, 15.04]);
  assert.deepEqual(merged.countryCodes, ["DE", "FR"]);
  assert.equal(merged.name, "Germany + France");
});

test("scaleAwareClickBbox produces exactly one scaled sector footprint", () => {
  const lat = 47.37;
  const lon = 8.54;
  const b1 = scaleAwareClickBbox(lat, lon, "OneToOne");
  const b5 = scaleAwareClickBbox(lat, lon, "OneToFive");
  const b10 = scaleAwareClickBbox(lat, lon, "OneToTen");
  const b19 = scaleAwareClickBbox(lat, lon, "OneToNineteen");

  const span1 = b1[2] - b1[0];
  const span5 = b5[2] - b5[0];
  const span10 = b10[2] - b10[0];
  const span19 = b19[2] - b19[0];

  assert.ok(Math.abs(span5 / span1 - 5) < 0.01);
  assert.ok(Math.abs(span10 / span1 - 10) < 0.01);
  assert.ok(Math.abs(span19 / span1 - 19) < 0.01);

  assert.ok(computeSectorGrid(b1, "OneToOne").totalSectors <= 4);
  assert.ok(computeSectorGrid(b19, "OneToNineteen").totalSectors <= 4);
});

test("normalizeBbox orders coordinates to [south, west, north, east]", () => {
  assert.deepEqual(
    normalizeBbox([48.0, 10.0], [46.0, 8.0]),
    [46.0, 8.0, 48.0, 10.0]
  );
  assert.deepEqual(
    normalizeBbox([46.0, 10.0], [48.0, 8.0]),
    [46.0, 8.0, 48.0, 10.0]
  );
});

test("formatBytes formats project disk usage cleanly", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2.0 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MB");
  assert.equal(formatBytes(2 * 1024 * 1024 * 1024), "2.00 GB");
});

test("parseWsMessage handles plain strings and structured JSON progress frames", () => {
  const plain = parseWsMessage("Fetching Overpass roads...");
  assert.equal(plain.text, "Fetching Overpass roads...");
  assert.equal(plain.progress, undefined);

  const json = parseWsMessage(
    JSON.stringify({
      type: "progress",
      project_id: "zurich_123456",
      stage: "dem",
      current: 2,
      total: 4,
      pct: 50,
      message: "Downloading elevation tiles (2/4)",
    })
  );
  assert.equal(json.text, "Downloading elevation tiles (2/4)");
  assert.equal(json.progress?.stage, "dem");
  assert.equal(json.progress?.pct, 50);
  assert.equal(json.progress?.current, 2);
  assert.equal(json.progress?.total, 4);

  // Clamps out-of-range pct
  const clamped = parseWsMessage(
    JSON.stringify({ type: "progress", pct: 145, message: "Done" })
  );
  assert.equal(clamped.progress?.pct, 100);

  // Invalid JSON falls back gracefully
  const bad = parseWsMessage("{not valid json");
  assert.equal(bad.text, "{not valid json");
  assert.equal(bad.progress, undefined);

  // Non-progress JSON falls back gracefully
  const other = parseWsMessage(JSON.stringify({ foo: "bar" }));
  assert.equal(other.text, '{"foo":"bar"}');
  assert.equal(other.progress, undefined);
});

test("estimateBuildingRetention reports accurate pre-export retention percentages", () => {
  const berlin = estimateBuildingRetention(12140, 1, 1200);
  assert.equal(berlin.plannedCount, 1200);
  assert.equal(berlin.retentionPct, 9.9);
  assert.equal(berlin.capped, true);

  const high = estimateBuildingRetention(12140, 1, 3000);
  assert.equal(high.plannedCount, 3000);
  assert.equal(high.retentionPct, 24.7);
  assert.equal(high.capped, true);

  const small = estimateBuildingRetention(180, 1, 1200);
  assert.equal(small.plannedCount, 180);
  assert.equal(small.retentionPct, 100);
  assert.equal(small.capped, false);

  const multiTile = estimateBuildingRetention(5000, 4, 1500);
  assert.equal(multiTile.plannedCount, 5000);
  assert.equal(multiTile.totalBudget, 6000);
  assert.equal(multiTile.retentionPct, 100);
  assert.equal(multiTile.capped, false);
});

test("defaultBuildingBudgetForTier maps every performance tier", () => {
  assert.equal(defaultBuildingBudgetForTier("ultra-light"), 600);
  assert.equal(defaultBuildingBudgetForTier("balanced"), 1800);
  assert.equal(defaultBuildingBudgetForTier("high"), 3500);
  assert.equal(defaultBuildingBudgetForTier("ultra"), 6000);
  assert.equal(defaultBuildingBudgetForTier("unknown"), 1800);
});

test("formatCertificationLabel clearly separates static, preview, editor, and playable certification", () => {
  assert.deepEqual(formatCertificationLabel("unverified_runtime"), {
    text: "Static Only · Runtime Unverified",
    cls: "unverified",
  });
  assert.deepEqual(formatCertificationLabel("preview_loaded"), {
    text: "Preview Loaded · Editor Unverified",
    cls: "partial",
  });
  assert.deepEqual(formatCertificationLabel("editor_validated"), {
    text: "Editor Validated · Drive Unverified",
    cls: "partial",
  });
  assert.deepEqual(formatCertificationLabel("playable_certified"), {
    text: "Playable Certified",
    cls: "playable",
  });
  assert.deepEqual(formatCertificationLabel("failed"), {
    text: "Validation Failed",
    cls: "failed",
  });
});

test("summarizeValidationMetrics extracts unified road graph, zero walls, corners, raw/mod errors, and build ID", () => {
  const okPills = summarizeValidationMetrics({
    serialized_road_count: 70,
    connected_component_count: 1,
    largest_component_road_pct: 100,
    surface_road_boundary_count: 0,
    prefab_boundary_count: 0,
    detached_prefab_count: 0,
    companies_reachable_from_garage: 2,
    total_company_depots: 2,
    spawn_height_above_surface_m: 0.15,
    corner_terrain_col_mismatch_count: 0,
    ets2_raw_error_count: 10,
    ets2_mod_error_count: 0,
    package_version: "0.5.1-wf.abcdef012345",
  });
  assert.equal(okPills.length, 8);
  assert.ok(okPills.slice(0, 7).every((p) => p.tone === "ok"));
  assert.equal(okPills[0].value, "70 · 100% unified");
  assert.equal(okPills[1].value, "0 walls");
  assert.equal(okPills[4].value, "+0.15m");
  assert.equal(okPills[5].value, "0 mismatches");
  assert.equal(okPills[6].value, "0 mod · 10 raw");
  assert.equal(okPills[7].value, "0.5.1-wf.abcdef012345");
  assert.equal(okPills[7].tone, "neutral");

  const badPills = summarizeValidationMetrics({
    serialized_road_count: 40,
    connected_component_count: 3,
    largest_component_road_pct: 62,
    surface_road_boundary_count: 4,
    prefab_boundary_count: 1,
    detached_prefab_count: 2,
    companies_reachable_from_garage: 0,
    total_company_depots: 2,
    spawn_height_above_surface_m: 120,
    corner_terrain_col_mismatch_count: 4,
    ets2_raw_error_count: 14,
    ets2_mod_error_count: 4,
  });
  assert.equal(badPills[0].tone, "bad");
  assert.equal(badPills[1].value, "5 wall(s)");
  assert.equal(badPills[1].tone, "bad");

  const v090Pills = summarizeValidationMetrics({
    unique_model_count: 52,
    landmark_model_count: 14,
    park_area_count: 6,
    playground_prop_count: 4,
    spline_detail_count: 88,
    footbridge_count: 2,
    walkway_tunnel_count: 3,
    tunnel_portal_count: 4,
    procedural_building_count: 1450,
    procedural_block_count: 48,
    walk_path_segments_draped: 620,
    zebra_crosswalk_count: 38,
    sidewalk_apron_count: 1120,
    stepped_part_count: 24,
    dynamic_street_sign_count: 54,
    living_mover_count: 42,
    seawall_segment_count: 18,
    iconic_bridge_count: 3,
    highway_gantry_count: 9,
  });
  assert.equal(v090Pills.find((p) => p.label === "Landmarks")?.value, "14 iconic");
  assert.equal(
    v090Pills.find((p) => p.label === "Living City")?.value,
    "6 parks · 4 play · 88 walkways · 5 crossings"
  );
  assert.equal(v090Pills.find((p) => p.label === "Portals")?.value, "4 tunnel");
  assert.equal(v090Pills.find((p) => p.label === "Custom Homes")?.value, "1450 in 48 blocks");
  assert.equal(v090Pills.find((p) => p.label === "Walk Paths")?.value, "620 draped");
  assert.equal(v090Pills.find((p) => p.label === "Crosswalks")?.value, "38 zebra");
  assert.equal(v090Pills.find((p) => p.label === "Sidewalks")?.value, "1120 curb aprons");
  assert.equal(v090Pills.find((p) => p.label === "3D Towers")?.value, "24 tiers");
  assert.equal(v090Pills.find((p) => p.label === "Street Signs")?.value, "54 live text");
  assert.equal(v090Pills.find((p) => p.label === "Living World")?.value, "42 movers");
  assert.equal(v090Pills.find((p) => p.label === "Seawalls")?.value, "18 quays");
  assert.equal(v090Pills.find((p) => p.label === "3D Bridges")?.value, "3 iconic");
  assert.equal(v090Pills.find((p) => p.label === "Gantries")?.value, "9 portals");
  assert.equal(badPills[2].tone, "bad");
  assert.equal(badPills[3].tone, "warn");
  assert.equal(badPills[4].tone, "bad");
  assert.equal(badPills[5].tone, "bad");
  assert.equal(badPills[6].tone, "bad");
});

test("parseValidationReport rejects malformed receipts safely", () => {
  assert.equal(parseValidationReport(null), null);
  assert.equal(parseValidationReport({}), null);
  assert.equal(
    parseValidationReport({ certification_status: "invalid", levels: [] }),
    null
  );
  assert.equal(
    parseValidationReport({
      certification_status: "editor_validated",
      levels: [{ id: "a", label: "A", status: "bogus", detail: "x" }],
    }),
    null
  );
  const prev = parseValidationReport({
    certification_status: "preview_loaded",
    playable_certified: false,
    levels: [
      { id: "archive_integrity", label: "1. Archive", status: "passed", detail: "ok" },
    ],
    errors: [],
    warnings: [],
  });
  assert.ok(prev !== null);
  assert.equal(prev!.certification_status, "preview_loaded");

  const valid = parseValidationReport({
    certification_status: "playable_certified",
    playable_certified: true,
    levels: [
      { id: "archive_integrity", label: "1. Archive", status: "passed", detail: "ok" },
    ],
    errors: [],
    warnings: [],
    metrics: { serialized_road_count: 70 },
  });
  assert.ok(valid !== null);
  assert.equal(valid!.certification_status, "playable_certified");
  assert.equal(valid!.levels.length, 1);
});

test("real world boundaries cover Arctic Canada, Greenland, Russia, Svalbard, and microstates with zero 72N cutoff", () => {
  const ca = getCountryBoundary("CA");
  const gl = getCountryBoundary("GL");
  const ru = getCountryBoundary("RU");
  const no = getCountryBoundary("NO");
  const de = getCountryBoundary("DE");
  const sg = getCountryBoundary("SG");
  assert.ok(ca && ca.bbox[2] >= 83.0, `Canada north must reach >= 83°N, got ${ca?.bbox[2]}`);
  assert.ok(gl && gl.bbox[2] >= 83.5, `Greenland north must reach >= 83.5°N, got ${gl?.bbox[2]}`);
  assert.ok(ru && ru.bbox[2] >= 81.0, `Russia north must reach >= 81°N, got ${ru?.bbox[2]}`);
  assert.ok(no && no.bbox[2] >= 80.4, `Norway+Svalbard north must reach >= 80.4°N, got ${no?.bbox[2]}`);
  assert.ok(
    de && (de.geom.type === "Polygon" || de.geom.type === "MultiPolygon"),
    "Germany must have crisp Natural Earth 50m polygon/multipolygon border"
  );
  assert.ok(sg && sg.name === "Singapore");

  const earth = ATLAS_PLACES.find((p) => p.id === "earth");
  const na = ATLAS_PLACES.find((p) => p.id === "north_america");
  const eu = ATLAS_PLACES.find((p) => p.id === "europe");
  assert.ok(earth?.geojson && earth.bbox[2] >= 83.5);
  assert.ok(na?.geojson && na.bbox[2] >= 83.5);
  assert.ok(eu?.geojson && eu.bbox[2] >= 80.5 && eu.bbox[1] <= -24.0);

  // Instant offline point-in-country lookup
  assert.equal(findCountryAtPoint(52.52, 13.405)?.iso, "DE");
  assert.equal(findCountryAtPoint(78.0, -42.0)?.iso, "GL");
  assert.equal(findCountryAtPoint(80.0, -80.0)?.iso, "CA");
  assert.equal(findCountryAtPoint(65.0, 100.0)?.iso, "RU");
  assert.equal(findCountryAtPoint(1.35, 103.82)?.iso, "SG");
  assert.equal(findCountryAtPoint(0.0, -150.0), null);
});

test("polygon-filtered sector plans exclude ocean/neighbors and cover 100% of Planet Earth", () => {
  assert.equal(scaleDivisor("OneToFifty"), 50);
  assert.equal(scaleDivisor("OneToOneHundred"), 100);
  assert.equal(scaleDivisor("OneToTwoHundredFifty"), 250);

  // Germany at 1:19 uses real border shape -> strictly fewer sectors than full rectangular bbox!
  const de = ATLAS_PLACES.find((p) => p.id === "de")!;
  const rectGrid = computeSectorGrid(de.bbox, "OneToNineteen");
  const polyPlan = computePolygonSectorPlan(
    de.geojson,
    de.bbox,
    "OneToNineteen",
    MAX_SECTOR_BUDGET,
    de.center,
    true
  );
  assert.equal(polyPlan.isPolygonFiltered, true);
  assert.ok(
    polyPlan.totalSectors < rectGrid.totalSectors,
    `Germany polygon sectors (${polyPlan.totalSectors}) must be fewer than rectangular box (${rectGrid.totalSectors})`
  );
  assert.equal(polyPlan.plannedSectors, polyPlan.totalSectors);
  assert.equal(polyPlan.features.length, polyPlan.plannedSectors);

  // Full Planet Earth at 1:250 covers 100% of ALL landmasses in well under 4,096 land sectors!
  const earth = getContinentBoundary("earth")!;
  const earthPlan = computePolygonSectorPlan(
    earth.geojson,
    earth.bbox,
    "OneToTwoHundredFifty",
    MAX_SECTOR_BUDGET,
    [20, 10],
    true
  );
  assert.equal(earthPlan.plannedSectors, earthPlan.totalSectors);
  assert.ok(
    earthPlan.totalSectors >= 120 && earthPlan.totalSectors <= 1600,
    `Expected realistic 100% Earth land-only sectors at 1:250, got ${earthPlan.totalSectors}`
  );

  // Auto-recommend finds a valid 100% full-coverage scale for Earth
  const rec = recommendFullCoverageScale(earth.geojson, earth.bbox, [20, 10], MAX_SECTOR_BUDGET);
  assert.ok(rec.sectors <= MAX_SECTOR_BUDGET);
  assert.ok(rec.scale === "OneToOneHundred" || rec.scale === "OneToTwoHundredFifty");

  // Multi-select Germany + France preserves real combined MultiPolygon (no giant rectangle!)
  const fr = ATLAS_PLACES.find((p) => p.id === "fr")!;
  const merged = mergePlaceBboxes([de, fr]);
  assert.ok(merged.geojson && (merged.geojson as { type: string }).type === "MultiPolygon");
});

test("v0.12.0 pass-1 fixes: exact Germany+Australia 1:19 plan, TM parity, antimeridian dual preview, unique IDs, mixed multi-select & fingerprint", () => {
  // 1. P1-01: Germany + Australia at 1:19 MUST run exact scan (never underestimate at 1,907!)
  const de = ATLAS_PLACES.find((p) => p.id === "de")!;
  const au = ATLAS_PLACES.find((p) => p.id === "au")!;
  const deAu = mergePlaceBboxes([de, au]);
  const plan19 = computePolygonSectorPlan(
    deAu.geojson,
    deAu.bbox,
    "OneToNineteen",
    MAX_SECTOR_BUDGET,
    deAu.center,
    false
  );
  assert.equal(plan19.isExact, true, "Germany + Australia at 1:19 must be exact");
  assert.equal(plan19.plannedSectors, plan19.totalSectors);
  assert.ok(
    plan19.totalSectors >= 1980,
    `Exact Germany + Australia at 1:19 must not drop sectors (got ${plan19.totalSectors})`
  );
  const rec = recommendFullCoverageScale(deAu.geojson, deAu.bbox, deAu.center, MAX_SECTOR_BUDGET);
  assert.equal(rec.isExact, true);
  assert.ok(rec.sectors <= MAX_SECTOR_BUDGET);

  // 2. P1-03: WGS-84 Transverse Mercator projector matches Rust round-trip at high latitude (<= 12° span)
  const tm = makeLocalProjector(78.0, 15.0, 6.0);
  const [px, py] = tm.project(79.5, 18.0);
  const [rlat, rlon] = tm.unproject(px, py);
  assert.ok(Math.abs(rlat - 79.5) < 1e-4, `TM round-trip lat drift: ${rlat}`);
  assert.ok(Math.abs(rlon - 18.0) < 1e-4, `TM round-trip lon drift: ${rlon}`);

  // 3. P1-02: Antimeridian-spanning Fiji emits preview polygons on BOTH eastern (+177..+180) and western (-180..-179) sides!
  const fj = getCountryBoundary("FJ")!;
  const fjPlan = computePolygonSectorPlan(
    fj.geom,
    fj.bbox,
    "OneToFifty",
    MAX_SECTOR_BUDGET,
    [-17.5, 179.0],
    true
  );
  const hasEast = fjPlan.features.some((f) =>
    f.geometry.coordinates[0].some((pt) => pt[0] > 170)
  );
  const hasWest = fjPlan.features.some((f) =>
    f.geometry.coordinates[0].some((pt) => pt[0] < -170)
  );
  assert.ok(hasEast && hasWest, "Fiji preview must cover BOTH sides of ±180° antimeridian");

  // 4. P1-05: Mixed multi-select (country with GeoJSON + unresolved custom city) preserves BOTH geometries!
  const customCity = {
    id: "custom_city",
    name: "Unresolved City",
    scope: "city" as const,
    areaKm2: 16,
    recommendedScale: "OneToOne" as const,
    bbox: [35.6, 139.6, 35.8, 139.8] as [number, number, number, number],
    center: [35.7, 139.7] as [number, number],
  };
  const mixed = mergePlaceBboxes([de, customCity]);
  const mixedPlan = computePolygonSectorPlan(
    mixed.geojson,
    mixed.bbox,
    "OneToOneHundred",
    MAX_SECTOR_BUDGET,
    mixed.center,
    true
  );
  const hitsJapanBox = mixedPlan.features.some((f) =>
    f.geometry.coordinates[0].some((pt) => pt[0] > 130)
  );
  assert.ok(hitsJapanBox, "Mixed multi-select must preserve unresolved fallback rectangle");

  // 5. P2-01 / P2-A: Unique boundary IDs AND canonical primary mapping (CY -> Cyprus, CY_N_CYPRUS -> N. Cyprus)
  const nCyprus = findCountryAtPoint(35.3, 33.6);
  const sCyprus = findCountryAtPoint(34.8, 33.0);
  assert.ok(nCyprus && sCyprus);
  assert.notEqual(nCyprus.boundaryId, sCyprus.boundaryId);
  assert.equal(getCountryBoundary("CY")?.name, "Cyprus");
  assert.equal(getCountryBoundary("CY")?.boundaryId, "CY");
  assert.equal(nCyprus.boundaryId, "CY_N_CYPRUS");
  assert.equal(getCountryBoundary("SO")?.name, "Somalia");
  assert.equal(getCountryBoundaryById(nCyprus.boundaryId)?.name, nCyprus.name);
  assert.equal(getCountryBoundaryById(sCyprus.boundaryId)?.name, sCyprus.name);

  // 6. P1-06: Stable geometry fingerprint changes when polygon coordinates change
  const fpA = boundaryFingerprint(de.geojson);
  const fpB = boundaryFingerprint(au.geojson);
  assert.notEqual(fpA, fpB);
  assert.equal(boundaryFingerprint(null), "none");
});

test("v0.12.0 pass-2 fixes: two-holes land strip, narrow 84N polar exactness, and hole work budget", () => {
  // 1. P1-A: Two interior rectangular holes separated by a narrow land strip inside 0..0.12° square -> ALL 16 sectors!
  const twoHoles = {
    type: "Polygon",
    coordinates: [
      [
        [0.0, 0.0],
        [0.12, 0.0],
        [0.12, 0.12],
        [0.0, 0.12],
        [0.0, 0.0],
      ],
      [
        [0.005, 0.005],
        [0.058, 0.005],
        [0.058, 0.115],
        [0.005, 0.115],
        [0.005, 0.005],
      ],
      [
        [0.062, 0.005],
        [0.115, 0.005],
        [0.115, 0.115],
        [0.062, 0.115],
        [0.062, 0.005],
      ],
    ],
  };
  const thPlan = computePolygonSectorPlan(
    twoHoles,
    [0.0, 0.0, 0.12, 0.12],
    "OneToOne",
    64,
    [0.06, 0.06],
    true
  );
  assert.equal(thPlan.isExact, true);
  // 4x4 grid has 16 cells: 2 cells in col 2 (0.072..0.108, y=0.036..0.108) lie 100% inside Hole 2 -> excluded.
  // The 2 cells in col 1 (0.036..0.072, y=0.036..0.108) have all 4 corners + center inside holes,
  // yet contain the narrow 0.058..0.062 land strip -> MUST be retained (14 sectors, NOT 12 and NOT 16)!
  assert.equal(
    thPlan.totalSectors,
    14,
    "Must retain all 14 land-intersecting sectors including strip between two holes (excluding 2 pure-hole cells)"
  );
  const coversStripCenter = thPlan.features.some((f) => {
    const ring = f.geometry.coordinates[0];
    const lons = ring.map((p) => p[0]);
    const lats = ring.map((p) => p[1]);
    return (
      Math.min(...lons) <= 0.06 &&
      Math.max(...lons) >= 0.06 &&
      Math.min(...lats) <= 0.055 &&
      Math.max(...lats) >= 0.055
    );
  });
  assert.equal(coversStripCenter, true, "Narrow land strip between two holes must be covered!");

  // 2. P1-C: Narrow polar polygon above 84°N (84.2..84.4°N, 10.0..10.1°E) returns genuinely intersecting exact sectors!
  const polarPoly = {
    type: "Polygon",
    coordinates: [
      [
        [10.0, 84.2],
        [10.1, 84.2],
        [10.1, 84.4],
        [10.0, 84.4],
        [10.0, 84.2],
      ],
    ],
  };
  const pPlan = computePolygonSectorPlan(
    polarPoly,
    [84.2, 10.0, 84.4, 10.1],
    "OneToOne",
    64,
    [84.3, 10.05],
    true
  );
  assert.equal(pPlan.isExact, true);
  assert.ok(pPlan.features.length >= 1);
  for (const feat of pPlan.features) {
    const lats = feat.geometry.coordinates[0].map((pt) => pt[1]);
    assert.ok(
      Math.max(...lats) >= 84.19 && Math.min(...lats) <= 84.41,
      `Every exact polar sector must overlap [84.2, 84.4], got lats=${lats}`
    );
  }

  // 3. P0-B: High-vertex hole polygon trips MAX_PLANNER_OPS cleanly (never freezes browser!)
  const heavyHole: number[][] = [];
  for (let i = 0; i < 4000; i++) {
    const ang = (i / 4000) * Math.PI * 2;
    heavyHole.push([5.0 + 2.0 * Math.cos(ang), 5.0 + 2.0 * Math.sin(ang)]);
  }
  heavyHole.push(heavyHole[0]);
  const heavyPoly = {
    type: "Polygon",
    coordinates: [
      [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 10],
        [0, 0],
      ],
      heavyHole,
    ],
  };
  const heavyPlan = computePolygonSectorPlan(
    heavyPoly,
    [0, 0, 10, 10],
    "OneToOne",
    4096,
    [5, 5],
    false
  );
  assert.equal(heavyPlan.isExact, false);
  assert.equal(heavyPlan.budgetExceeded, true);

  // 4. NEW-P1-1: Real fine-scale countries (France 1:1, USA 1:10) and high-vertex Nominatim borders
  //    (5k & 15k verts) with budget 16 MUST succeed cleanly via anchor-windowed spiral planning!
  const fr = getCountryBoundary("FR");
  assert.ok(fr);
  const fr1to1 = computePolygonSectorPlan(fr.geojson, fr.bbox, "OneToOne", 16, [48.8566, 2.3522], false);
  assert.notEqual(fr1to1.budgetExceeded, true, "France at 1:1 (budget 16) must not exceed budget");
  assert.equal(fr1to1.plannedSectors, 16);

  const us = getCountryBoundary("US");
  assert.ok(us);
  const us1to10 = computePolygonSectorPlan(us.geojson, us.bbox, "OneToTen", 16, [39.8, -98.5], false);
  assert.notEqual(us1to10.budgetExceeded, true, "USA at 1:10 (budget 16) must not exceed budget");
  assert.equal(us1to10.plannedSectors, 16);

  for (const [verts, scale] of [
    [5000, "OneToOne"],
    [5000, "OneToFive"],
    [15000, "OneToTen"],
  ] as const) {
    const nomRing: number[][] = [];
    for (let i = 0; i < verts; i++) {
      const ang = (i / verts) * Math.PI * 2;
      nomRing.push([10.4 + 4.0 * Math.cos(ang), 51.1 + 3.5 * Math.sin(ang)]);
    }
    nomRing.push(nomRing[0]);
    const nomPlan = computePolygonSectorPlan(
      { type: "Polygon", coordinates: [nomRing] },
      [47.6, 6.4, 54.6, 14.4],
      scale,
      16,
      [51.1, 10.4],
      false
    );
    assert.notEqual(
      nomPlan.budgetExceeded,
      true,
      `Realistic ${verts}-vertex region at ${scale} (budget 16) must succeed cleanly`
    );
    assert.equal(nomPlan.plannedSectors, 16);
  }
});

test("v0.13.0: formatBytes supports TB/PB and output size estimator scales cleanly across MB, GB, and TB", async () => {
  const { estimateWorldOutputSizes, formatByteRange, formatBytes } = await import("../src/utils.ts");
  assert.equal(formatBytes(1024 ** 4 * 1.5), "1.50 TB");
  assert.equal(formatBytes(1024 ** 5 * 2.25), "2.25 PB");
  assert.ok(formatByteRange(24 * 1024 ** 2, 54 * 1024 ** 2).includes("MB"));
  assert.ok(formatByteRange(1.2 * 1024 ** 4, 2.4 * 1024 ** 4).includes("TB"));

  // Single city tile (ETS2 1:1 Balanced) stays in realistic tens of MB
  const cityEst = estimateWorldOutputSizes({
    plannedSectors: 1,
    scale: "OneToOne",
    preset: "Balanced",
    offlineDemo: false,
    pluginId: "scs",
    perfTier: "balanced",
    buildingBudget: 1800,
  });
  assert.equal(cityEst.storageTier, "light");
  assert.ok(cityEst.exportMinBytes >= 15 * 1024 ** 2 && cityEst.exportMaxBytes <= 90 * 1024 ** 2);

  // Full Planet Earth (977 sectors, ETS2 1:250) scales cleanly into multi-GB
  const earthEst = estimateWorldOutputSizes({
    plannedSectors: 977,
    scale: "OneToTwoHundredFifty",
    preset: "Balanced",
    offlineDemo: false,
    pluginId: "scs",
    perfTier: "balanced",
    buildingBudget: 1800,
  });
  assert.ok(earthEst.exportMaxBytes >= 1024 ** 3, "Earth ETS2 mod estimate should reach GB range");

  // Mega 1:1 Minecraft export (4,096 sectors) scales honestly into TB territory!
  const mcMega = estimateWorldOutputSizes({
    plannedSectors: 4096,
    scale: "OneToOne",
    preset: "Ultra",
    offlineDemo: false,
    pluginId: "minecraft",
    minecraftScale: 1,
  });
  assert.equal(mcMega.storageTier, "massive");
  assert.ok(mcMega.exportMaxBytes >= 1024 ** 4, "4,096-sector 1:1 Minecraft estimate should reach TB range");

  // P2-9 edge cases: boundary rounding, inverted range, NaN sanitization, zero sectors
  assert.equal(formatBytes(1024 * 1024 - 1), "1.0 MB");
  assert.equal(formatByteRange(1024 * 1024 - 1, 1024 * 1024), "~1.0 MB");
  assert.equal(formatByteRange(100, 50), "~50–100 B");
  assert.equal(formatByteRange(Number.NaN, Number.NaN), "0 B");
  const zeroEst = estimateWorldOutputSizes({
    plannedSectors: 0,
    scale: "OneToOne",
    preset: "Balanced",
    offlineDemo: false,
    pluginId: "scs",
  });
  assert.equal(zeroEst.totalMaxBytes, 0);
  const nanEst = estimateWorldOutputSizes({
    plannedSectors: Number.NaN,
    scale: "OneToOne",
    preset: "Balanced",
    offlineDemo: false,
    pluginId: "minecraft",
    minecraftScale: Number.NaN,
    buildingBudget: Number.NaN,
  });
  assert.equal(nanEst.totalMaxBytes, 0);
  assert.ok(Number.isFinite(nanEst.exportMaxBytes));
});

test("v0.13.0 P1-1: all 242 bundled 50m countries plan across all scales at budget=64 and Full Coverage (4096) with ZERO budgetExceeded regressions, while 50k adversarial hole still trips budget", async () => {
  const { getAllCountryBoundaries } = await import("../src/data/worldBoundaries.ts");
  const allCountries = getAllCountryBoundaries();
  assert.equal(allCountries.length, 242);

  // Sweep ALL 242 countries across 1:19, 1:10, 1:5, and 1:1 at BOTH budget=64 AND Full Coverage (budget=4096)!
  for (const budget of [64, 4096] as const) {
    for (const c of allCountries) {
      const center: [number, number] = [(c.bbox[0] + c.bbox[2]) / 2, (c.bbox[1] + c.bbox[3]) / 2];
      for (const scale of ["OneToNineteen", "OneToTen", "OneToFive", "OneToOne"] as const) {
        const plan = computePolygonSectorPlan(c.geom, c.bbox, scale, budget, center, false);
        assert.notEqual(
          plan.budgetExceeded,
          true,
          `${c.name} (${c.iso}) at ${scale} (budget=${budget}) exceeded planner budget`
        );
        assert.ok(
          plan.plannedSectors >= 1,
          `${c.name} at ${scale} (budget=${budget}) returned 0 sectors`
        );
      }
    }
  }

  // Adversarial 50,000-vertex hole polygon MUST still trip budgetExceeded cleanly (even on land anchor)
  const hugeHole: number[][] = [];
  for (let i = 0; i < 50_000; i++) {
    const ang = (i / 50_000) * Math.PI * 2;
    hugeHole.push([5.0 + 2.0 * Math.cos(ang), 5.0 + 2.0 * Math.sin(ang)]);
  }
  hugeHole.push(hugeHole[0]);
  const hugeHolePoly = {
    type: "Polygon",
    coordinates: [
      [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 10],
        [0, 0],
      ],
      hugeHole,
    ],
  };
  const advEmptyAnchor = computePolygonSectorPlan(
    hugeHolePoly,
    [0, 0, 10, 10],
    "OneToOne",
    4096,
    [5, 5],
    false
  );
  assert.equal(advEmptyAnchor.isExact, false);
  assert.equal(advEmptyAnchor.budgetExceeded, true);

  const advLandAnchor = computePolygonSectorPlan(
    hugeHolePoly,
    [0, 0, 10, 10],
    "OneToOne",
    4096,
    [1, 1],
    false
  );
  assert.equal(advLandAnchor.isExact, false);
  assert.equal(advLandAnchor.budgetExceeded, true);
});

test("v0.14.0: transfer speed, ETA clock, and extended multi-stream WS progress frames parse cleanly", async () => {
  const { formatEta, formatEtaClock, formatTransferSpeed, parseWsMessage } = await import(
    "../src/utils.ts"
  );
  assert.equal(formatTransferSpeed(142.8 * 1024 * 1024), "142.8 MB/s");
  assert.equal(formatTransferSpeed(512 * 1024), "512 KB/s");
  assert.equal(formatTransferSpeed(0), "");
  assert.equal(formatEta(45), "45s");
  assert.equal(formatEta(612), "10m 12s");
  assert.equal(formatEta(3725), "1h 02m");
  assert.equal(formatEta(Number.NaN), "");
  const fixedNow = new Date(2026, 11, 26, 22, 10, 0).getTime();
  assert.equal(formatEtaClock(600, fixedNow), "~22:20");

  const parsed = parseWsMessage(
    JSON.stringify({
      type: "progress",
      project_id: "pbf_download",
      stage: "pbf",
      current: 15,
      total: 100,
      pct: 15,
      message: "Downloading latest Planet Earth: 13.5 GB / 89.94 GB (15.0%) · 142.8 MB/s · 24 streams · ETA 9m 15s",
      downloaded_bytes: 14_500_000_000,
      total_bytes: 96_568_245_666,
      resumed_bytes: 0,
      speed_bps: 149_736_652,
      eta_seconds: 555,
      active_streams: 24,
      target_streams: 24,
    })
  );
  assert.ok(parsed.progress);
  assert.equal(parsed.progress.active_streams, 24);
  assert.equal(parsed.progress.eta_seconds, 555);
  assert.equal(parsed.progress.downloaded_bytes, 14_500_000_000);

  // Per-extract progress isolation & consecutive transfer Activity Log lifecycle (P2-4 / Pass-2 P2)
  const { nextProgressLogDecision, progressFrameMatchesActive } = await import("../src/utils.ts");
  assert.equal(progressFrameMatchesActive("pbf_download:DE", null, "DE", false), true);
  assert.equal(progressFrameMatchesActive("pbf_download:EARTH", null, "DE", false), false);
  assert.equal(progressFrameMatchesActive("app_update", null, "DE", false), false);
  assert.equal(progressFrameMatchesActive("app_update", null, null, true), true);

  // Run 1: 0% -> 0% -> 50% -> 100% -> 100% logs ONLY start and first completion!
  let sKey: string | null = null;
  let cKey: string | null = null;
  let logged = 0;
  for (const pct of [0, 0, 15, 50, 100, 100]) {
    const dec = nextProgressLogDecision(sKey, cKey, "pbf_download:DE", "pbf", pct);
    sKey = dec.nextStageKey;
    cKey = dec.nextCompletedKey;
    if (dec.shouldLog) logged += 1;
  }
  assert.equal(logged, 2, "Single transfer must log only stage start and first 100% completion");

  // Resetting refs between consecutive identical transfers guarantees Run 2 logs start + completion!
  sKey = null;
  cKey = null;
  let loggedRun2 = 0;
  for (const pct of [0, 42, 100]) {
    const dec = nextProgressLogDecision(sKey, cKey, "pbf_download:DE", "pbf", pct);
    sKey = dec.nextStageKey;
    cKey = dec.nextCompletedKey;
    if (dec.shouldLog) loggedRun2 += 1;
  }
  assert.equal(loggedRun2, 2, "Consecutive identical transfer must log fresh start and completion");
});

test("v0.15.0: Multi-Part 1:19 Global Atlas client API exports are defined cleanly", async () => {
  const api = await import("../src/api.ts");
  for (const fn of [
    "getAtlas19Status",
    "exportAtlas19Part",
    "toggleAtlas19Part",
    "removeAtlas19Part",
    "verifyAtlas19Combo",
    "installAtlas19Ets2",
    "validateAtlas19Editor",
  ]) {
    assert.equal(typeof (api as Record<string, unknown>)[fn], "function", `Missing API export ${fn}`);
  }
});

test("v0.15.0 Pass-1 fixes: catalog region focus clears saved project target & stale PBF, and combo banner handles Validation/error outcomes accurately", async () => {
  const {
    computeCatalogRegionFocusTransition,
    extractPluginValidation,
    resolveComboBannerTone,
  } = await import("../src/utils.ts");

  // P0-02: Opening saved project A and then loading curated Atlas region B MUST clear openedProjectId
  // and produce a distinct build target projectId (never overwriting project A!)
  const savedProjectA = "saved_berlin_custom_a1b2c3";
  const uncachedRegion = computeCatalogRegionFocusTransition(
    {
      slug: "eu_west",
      name: "Western Europe & British Isles",
      bbox: [41.3, -10.6, 60.9, 9.6],
      est_sectors_19: 210,
      pbf_cached: false,
      pbf_local_path: null,
    },
    4096
  );
  assert.equal(uncachedRegion.openedProjectId, null);
  assert.notEqual(uncachedRegion.projectId, savedProjectA);
  assert.equal(uncachedRegion.activeCatalogSlug, "eu_west");
  assert.equal(uncachedRegion.scale, "OneToNineteen");
  // P2-06: Uncached region MUST clear incompatible PBF and switch back to live source
  assert.equal(uncachedRegion.pbfPath, "");
  assert.equal(uncachedRegion.sourceKind, "live");

  const cachedRegion = computeCatalogRegionFocusTransition(
    {
      slug: "eu_central",
      name: "Central Europe & Alps",
      bbox: [45.8, 5.8, 55.1, 24.2],
      est_sectors_19: 168,
      pbf_cached: true,
      pbf_local_path: "/ws/pbf/europe-latest.osm.pbf",
    },
    4096
  );
  assert.equal(cachedRegion.pbfPath, "/ws/pbf/europe-latest.osm.pbf");
  assert.equal(cachedRegion.sourceKind, "pbf");

  // P1-09: Extract both uppercase `Validation` (C# VerifyResult) and lowercase `validation`,
  // and NEVER render a green `"ok"` banner when outcome !== "ok" or certification failed!
  const failedCSharpPayload = {
    Validation: {
      certification_status: "failed",
      playable_certified: false,
      levels: [{ id: "archive_integrity", label: "1. Archive", status: "failed", detail: "bad" }],
      errors: ["Overlapping sector"],
      warnings: [],
    },
  };
  const parsedFailed = extractPluginValidation(failedCSharpPayload);
  assert.ok(parsedFailed);
  assert.equal(parsedFailed!.certification_status, "failed");
  assert.equal(resolveComboBannerTone("error", parsedFailed), "warn");
  assert.equal(resolveComboBannerTone("ok", parsedFailed), "warn");
  assert.equal(resolveComboBannerTone("error", null), "warn");
  assert.equal(resolveComboBannerTone(null, null), "warn");

  const passedPayload = {
    Validation: {
      certification_status: "editor_validated",
      playable_certified: false,
      levels: [{ id: "ets2_editor_validation", label: "3. Editor", status: "passed", detail: "0 errors" }],
      errors: [],
      warnings: [],
    },
  };
  const parsedPassed = extractPluginValidation(passedPayload);
  assert.equal(resolveComboBannerTone("ok", parsedPassed), "ok");
  assert.equal(resolveComboBannerTone("error", parsedPassed), "warn");

  // NEW-P2-01: Cross-game view projection zeroes nav counts, parts, AND catalog Active/Paused pills
  // whenever status belongs to another game target or is null after a failed refresh!
  const { projectAtlas19PanelView, resolvePreferredPbfExtract } = await import("../src/utils.ts");
  const ets2Status = {
    game_target: "ets2",
    summary: { built_part_count: 2, active_part_count: 2, core_ready: true },
    parts: [{ part_tag: "01" }, { part_tag: "02" }],
    catalog: [
      {
        slug: "eu_central",
        built: true,
        enabled: true,
        built_project_id: "eu_central_1",
        emitted_sector_count: 9,
        archive_bytes: 123456,
      },
    ],
  };
  const ets2View = projectAtlas19PanelView(ets2Status, "ets2");
  assert.equal(ets2View.statusMatchesGame, true);
  assert.equal(ets2View.navBuiltCount, 2);
  assert.equal(ets2View.catalog[0].built, true);
  assert.equal(ets2View.catalog[0].enabled, true);

  const atsStaleView = projectAtlas19PanelView(ets2Status, "ats");
  assert.equal(atsStaleView.statusMatchesGame, false);
  assert.equal(atsStaleView.navBuiltCount, 0);
  assert.equal(atsStaleView.parts.length, 0);
  assert.equal(atsStaleView.hasActiveParts, false);
  assert.equal(atsStaleView.catalog[0].built, false);
  assert.equal(atsStaleView.catalog[0].enabled, false);

  const atsFailedView = projectAtlas19PanelView(null, "ats");
  assert.equal(atsFailedView.statusMatchesGame, false);
  assert.equal(atsFailedView.navBuiltCount, 0);
  assert.equal(atsFailedView.hasActiveParts, false);

  // NEW-P2-02: Uncached multi-country curated pack (Central Europe & Alps -> pbf_key=EUROPE, countryCode=DE)
  // MUST recommend EUROPE (not single-country DE!) inside the ordinary Build inspector!
  const recPbf = resolvePreferredPbfExtract({
    pbfCatalog: [{ key: "DE" }, { key: "EUROPE" }, { key: "EARTH" }],
    activeCatalogPbfKey: "EUROPE",
    selectedPlaces: [
      {
        id: "atlas19_eu_central",
        name: "Central Europe & Alps",
        scope: "region",
        countryCode: "DE",
      },
    ],
    fallbackCountryCode: "DE",
    continentKeyForName: (n) => (n?.toLowerCase() === "europe" ? "EUROPE" : null),
    countryContinentForCode: () => "Europe",
  });
  assert.equal(recPbf?.key, "EUROPE");

  // P3-P2-05, P4-P2-01 & P4-P2-02: Pre-build coverage warning, canonical filename parity,
  // delayed status reconciliation, and coverage-unverified fallback when PBF catalog is unavailable!
  const { checkCuratedPbfCoverageWarning, reconcileCuratedProjectIdentity } = await import("../src/utils.ts");
  const mockPbfCatalog = [
    {
      key: "DE",
      label: "Germany",
      scope: "country",
      url: "https://download.geofabrik.de/europe/germany-latest.osm.pbf",
      canonical_filename: "germany.osm.pbf",
      local_path: null,
    },
    {
      key: "EUROPE",
      label: "Europe",
      scope: "continent",
      url: "https://download.geofabrik.de/europe-latest.osm.pbf",
      canonical_filename: "europe.osm.pbf",
      local_path: null,
    },
    {
      key: "EARTH",
      label: "Planet Earth",
      scope: "planet",
      url: "https://planet.openstreetmap.org/pbf/planet-latest.osm.pbf",
      canonical_filename: "planet.osm.pbf",
      local_path: null,
    },
  ];
  const warnDe = checkCuratedPbfCoverageWarning({
    activeCatalogName: "Central Europe & Alps",
    activeCatalogPbfKey: "EUROPE",
    pbfPath: "C:\\maps\\germany-latest.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.ok(warnDe && warnDe.includes("Partial source coverage") && warnDe.includes("EUROPE"));

  const warnDeCanon = checkCuratedPbfCoverageWarning({
    activeCatalogName: "Central Europe & Alps",
    activeCatalogPbfKey: "EUROPE",
    pbfPath: "C:\\external\\germany.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.ok(warnDeCanon && warnDeCanon.includes("Partial source coverage") && warnDeCanon.includes("Germany"));

  const okEurope = checkCuratedPbfCoverageWarning({
    activeCatalogName: "Central Europe & Alps",
    activeCatalogPbfKey: "EUROPE",
    pbfPath: "C:\\maps\\europe-latest.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.equal(okEurope, null);

  // P4-P2-02: Canonical filenames (europe.osm.pbf & planet.osm.pbf) accepted BOTH without and with local_path!
  for (const withCachedPaths of [false, true]) {
    const cat = mockPbfCatalog.map((e) => ({
      ...e,
      local_path: withCachedPaths ? `C:\\cache\\${e.key.toLowerCase()}-latest.osm.pbf` : null,
    }));
    assert.equal(
      checkCuratedPbfCoverageWarning({
        activeCatalogName: "Central Europe & Alps",
        activeCatalogPbfKey: "EUROPE",
        pbfPath: "D:\\external\\europe.osm.pbf",
        pbfCatalog: cat,
      }),
      null
    );
    assert.equal(
      checkCuratedPbfCoverageWarning({
        activeCatalogName: "Central Europe & Alps",
        activeCatalogPbfKey: "EUROPE",
        pbfPath: "D:\\external\\planet.osm.pbf",
        pbfCatalog: cat,
      }),
      null
    );
  }

  const okPlanet = checkCuratedPbfCoverageWarning({
    activeCatalogName: "Central Europe & Alps",
    activeCatalogPbfKey: "EUROPE",
    pbfPath: "C:\\maps\\planet-latest.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.equal(okPlanet, null);

  // P4-P2-01: Reopening a curated project BEFORE Atlas status loads, then receiving delayed status,
  // reconciles curated identity, retains it across a subsequent failed refresh, and surfaces warning!
  const beforeStatus = reconcileCuratedProjectIdentity({
    openedProjectId: "curated_eu_central",
    gameTarget: "ets2",
    atlas19Status: null,
    currentSlug: null,
    currentPbfKey: null,
    currentName: null,
  });
  assert.equal(beforeStatus.slug, null);

  const afterStatus = reconcileCuratedProjectIdentity({
    openedProjectId: "curated_eu_central",
    gameTarget: "ets2",
    atlas19Status: {
      game_target: "ets2",
      parts: [{ project_id: "curated_eu_central", catalog_slug: "eu_central" }],
      catalog: [{ slug: "eu_central", name: "Central Europe & Alps", pbf_key: "EUROPE" }],
    },
    currentSlug: beforeStatus.slug,
    currentPbfKey: beforeStatus.pbfKey,
    currentName: beforeStatus.name,
  });
  assert.equal(afterStatus.slug, "eu_central");
  assert.equal(afterStatus.pbfKey, "EUROPE");
  assert.equal(afterStatus.name, "Central Europe & Alps");

  const afterTransientFail = reconcileCuratedProjectIdentity({
    openedProjectId: "curated_eu_central",
    gameTarget: "ets2",
    atlas19Status: null,
    currentSlug: afterStatus.slug,
    currentPbfKey: afterStatus.pbfKey,
    currentName: afterStatus.name,
  });
  assert.equal(afterTransientFail.pbfKey, "EUROPE");
  const delayedWarn = checkCuratedPbfCoverageWarning({
    activeCatalogName: afterTransientFail.name,
    activeCatalogPbfKey: afterTransientFail.pbfKey,
    pbfPath: "C:\\maps\\germany-latest.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.ok(delayedWarn && delayedWarn.includes("Partial source coverage"));

  // P5-P2-01: Opening a registered curated project while Atlas status is pending, switching
  // to Local PBF BEFORE status arrives (which clears openedProjectId), and then receiving
  // Atlas status MUST still reconcile curated identity and trigger the partial-coverage warning!
  const { computeDataSourceChangeTransition } = await import("../src/utils.ts");
  const openedId = "central_europe_alps_611e46";
  const afterSourceSwitch = computeDataSourceChangeTransition("pbf", openedId);
  assert.equal(afterSourceSwitch.openedProjectId, null);
  assert.equal(afterSourceSwitch.curatedLookupProjectId, openedId);
  assert.equal(afterSourceSwitch.sourceKind, "pbf");
  assert.equal(afterSourceSwitch.offlineDemo, false);

  const reconciledAfterSourceSwitch = reconcileCuratedProjectIdentity({
    openedProjectId: afterSourceSwitch.openedProjectId,
    curatedLookupProjectId: afterSourceSwitch.curatedLookupProjectId,
    fallbackProjectId: openedId,
    gameTarget: "ets2",
    atlas19Status: {
      game_target: "ets2",
      parts: [{ project_id: openedId, catalog_slug: "eu_central" }],
      catalog: [{ slug: "eu_central", name: "Central Europe & Alps", pbf_key: "EUROPE" }],
    },
    currentSlug: null,
    currentPbfKey: null,
    currentName: null,
  });
  assert.equal(reconciledAfterSourceSwitch.slug, "eu_central");
  assert.equal(reconciledAfterSourceSwitch.pbfKey, "EUROPE");
  assert.equal(reconciledAfterSourceSwitch.name, "Central Europe & Alps");
  const warnAfterEarlyPbfSwitch = checkCuratedPbfCoverageWarning({
    activeCatalogName: reconciledAfterSourceSwitch.name,
    activeCatalogPbfKey: reconciledAfterSourceSwitch.pbfKey,
    pbfPath: "C:\\maps\\germany.osm.pbf",
    pbfCatalog: mockPbfCatalog,
  });
  assert.ok(
    warnAfterEarlyPbfSwitch &&
      warnAfterEarlyPbfSwitch.includes("Partial source coverage") &&
      warnAfterEarlyPbfSwitch.includes("EUROPE")
  );

  // P4-P2-01: When PBF catalog fails to load ([]), emit an explicit coverage-unverified warning!
  const unverifiedWarn = checkCuratedPbfCoverageWarning({
    activeCatalogName: "Central Europe & Alps",
    activeCatalogPbfKey: "EUROPE",
    pbfPath: "C:\\maps\\germany-latest.osm.pbf",
    pbfCatalog: [],
  });
  assert.ok(unverifiedWarn && unverifiedWarn.includes("Source coverage unverified"));
});

test("v0.16.0: Keep 1:19 quick-intent maps Earth/continent/country/bbox cleanly, leaves unmatched empty, and enforces full-coverage & safe auto-install batch rules", async () => {
  const {
    atlas19BatchProjectId,
    computeAtlas19BatchSummary,
    computeAtlas19BatchTileBudget,
    resolveAtlas19QuickIntent,
    shouldAutoInstallAtlas19Batch,
    slugify,
  } = await import("../src/utils.ts");
  const sampleCatalog = [
    {
      slug: "eu_central",
      name: "Central Europe & Alps",
      continent: "Europe",
      bbox: [45.8, 5.8, 55.1, 24.2] as [number, number, number, number],
      country_codes: ["DE", "AT", "CH"],
      pbf_key: "EUROPE",
      pbf_cached: true,
      pbf_source_key: "EARTH",
      est_sectors_19: 168,
      full_rect_sectors_19: 252,
      est_archive_mb: 840,
      built: false,
    },
    {
      slug: "eu_west",
      name: "Western Europe & British Isles",
      continent: "Europe",
      bbox: [41.3, -10.6, 60.9, 9.6] as [number, number, number, number],
      country_codes: ["GB", "FR"],
      pbf_key: "EUROPE",
      pbf_cached: true,
      pbf_source_key: "EARTH",
      est_sectors_19: 210,
      full_rect_sectors_19: 828,
      est_archive_mb: 1050,
      built: true,
    },
    {
      slug: "as_korea_japan",
      name: "Japan & Korean Peninsula",
      continent: "Asia",
      bbox: [30.2, 124.2, 45.6, 145.9] as [number, number, number, number],
      country_codes: ["JP", "KR"],
      pbf_key: "ASIA",
      pbf_cached: false,
      pbf_source_key: null,
      est_sectors_19: 145,
      full_rect_sectors_19: 598,
      est_archive_mb: 980,
      built: false,
    },
  ];

  // 1. Earth -> All + selects unbuilt packs across Earth
  const earthIntent = resolveAtlas19QuickIntent({
    placeName: "Earth — Full Planet",
    placeScope: "continent",
    catalog: sampleCatalog,
  });
  assert.equal(earthIntent.continentFilter, "All");
  assert.deepEqual(earthIntent.selectedSlugs, ["eu_central", "as_korea_japan"]);

  // 2. Europe -> Europe filter + unbuilt European packs
  const euIntent = resolveAtlas19QuickIntent({
    placeName: "Europe",
    placeScope: "continent",
    catalog: sampleCatalog,
  });
  assert.equal(euIntent.continentFilter, "Europe");
  assert.deepEqual(euIntent.selectedSlugs, ["eu_central"]);

  // 3. Germany -> Europe filter + eu_central specifically
  const deIntent = resolveAtlas19QuickIntent({
    placeName: "Germany",
    placeScope: "country",
    countryCode: "DE",
    parent: "Europe",
    catalog: sampleCatalog,
  });
  assert.equal(deIntent.continentFilter, "Europe");
  assert.deepEqual(deIntent.selectedSlugs, ["eu_central"]);

  // 4. P2-07: Custom bbox overlaps Japan -> selects as_korea_japan; open ocean/Antarctica -> empty!
  const jpBoxIntent = resolveAtlas19QuickIntent({
    placeName: "Custom Tokyo Box",
    placeScope: "custom",
    placeBbox: [35.0, 139.0, 36.0, 140.0],
    catalog: sampleCatalog,
  });
  assert.deepEqual(jpBoxIntent.selectedSlugs, ["as_korea_japan"]);

  const oceanIntent = resolveAtlas19QuickIntent({
    placeName: "South Pole Station",
    placeScope: "custom",
    placeBbox: [-85.0, -10.0, -80.0, 10.0],
    catalog: sampleCatalog,
  });
  assert.deepEqual(oceanIntent.selectedSlugs, []);

  // 5. P1-01: Batch tile budget MUST use exact projection-aware full rectangular sectors (NOT land-only or linear!)
  assert.equal(computeAtlas19BatchTileBudget(sampleCatalog[0]), 252);
  assert.equal(
    computeAtlas19BatchTileBudget({
      bbox: sampleCatalog[1].bbox,
      est_sectors_19: 210,
    }),
    828
  );

  // 6. P1-09: Dedicated batch project ID never collides with manual catalog project ID
  assert.notEqual(
    atlas19BatchProjectId("eu_central"),
    slugify("Central Europe & Alps", sampleCatalog[0].bbox)
  );
  assert.equal(atlas19BatchProjectId("eu_central"), "atlas19_batch_eu_central");

  // 7. P2-04: Auto-install ONLY triggers when 100% of requested parts succeeded + fresh Core + not stopped/cancelled
  assert.equal(
    shouldAutoInstallAtlas19Batch({
      autoInstall: true,
      requestedCount: 3,
      completed: 3,
      failed: 0,
      cancelled: false,
      stoppedEarly: false,
      coreFresh: true,
    }),
    true
  );
  assert.equal(
    shouldAutoInstallAtlas19Batch({
      autoInstall: true,
      requestedCount: 3,
      completed: 2,
      failed: 1,
      cancelled: false,
      stoppedEarly: false,
      coreFresh: true,
    }),
    false
  );
  assert.equal(
    shouldAutoInstallAtlas19Batch({
      autoInstall: true,
      requestedCount: 3,
      completed: 1,
      failed: 0,
      cancelled: false,
      stoppedEarly: true,
      coreFresh: true,
    }),
    false
  );
  assert.equal(
    shouldAutoInstallAtlas19Batch({
      autoInstall: true,
      requestedCount: 3,
      completed: 3,
      failed: 0,
      cancelled: false,
      stoppedEarly: false,
      coreFresh: false,
    }),
    false
  );

  // 8. Batch summary accurately tallies sectors, bytes, Planet Earth PBF readiness, and missing keys
  const sum = computeAtlas19BatchSummary(sampleCatalog, ["eu_central", "as_korea_japan"]);
  assert.equal(sum.count, 2);
  assert.equal(sum.readyCount, 1);
  assert.equal(sum.usesPlanetPbf, true);
  assert.equal(sum.totalSectors, 168 + 145);
  assert.deepEqual(sum.missingPbfKeys, ["ASIA"]);

  // 9. Pass-2 P1-05, P2-02, P2-05: Mixed-ready selections MUST NEVER auto-install, unconfirmed Core
  //    MUST surface an explicit error, projection-aware fallback matches Web Mercator for US West,
  //    and unmatched country with `parent: "Europe"` matches ONLY bbox overlap (NOT the whole continent)!
  const { evaluateAtlas19BatchCompletion } = await import("../src/utils.ts");
  const mixedReadyEval = evaluateAtlas19BatchCompletion({
    autoInstall: true,
    requestedCount: 10,
    readyCount: 3,
    completed: 3,
    failed: 0,
    cancelled: false,
    stoppedEarly: false,
    coreConfirmedFresh: true,
  });
  assert.equal(mixedReadyEval.skippedUnavailable, 7);
  assert.equal(mixedReadyEval.allowAutoInstall, false);
  assert.equal(mixedReadyEval.coreUnconfirmedError, null);

  const unconfirmedCoreEval = evaluateAtlas19BatchCompletion({
    autoInstall: true,
    requestedCount: 2,
    readyCount: 2,
    completed: 2,
    failed: 0,
    cancelled: false,
    stoppedEarly: false,
    coreConfirmedFresh: false,
  });
  assert.equal(unconfirmedCoreEval.allowAutoInstall, false);
  assert.ok(unconfirmedCoreEval.coreUnconfirmedError?.includes("Rebuild Shared Core"));

  // Projection-aware fallback for US West (`[31.3, -125, 49.1, -102]`): 29x30 = 870 sectors (Web Mercator!)
  assert.equal(
    computeAtlas19BatchTileBudget({
      bbox: [31.3, -125.0, 49.1, -102.0],
      est_sectors_19: 520,
    }),
    870
  );

  // Unmatched country with `parent: "Europe"` + bbox in Berlin -> selects ONLY `eu_central`, NOT all of Europe!
  const parentFallback = resolveAtlas19QuickIntent({
    placeName: "Custom Central Spot",
    placeScope: "country",
    countryCode: "XX",
    parent: "Europe",
    placeBbox: [52.0, 13.0, 53.0, 14.0],
    catalog: sampleCatalog,
  });
  assert.deepEqual(parentFallback.selectedSlugs, ["eu_central"]);
  // Unmatched country with `parent: "Europe"` + no overlapping bbox -> empty, NOT all of Europe!
  const parentNoBox = resolveAtlas19QuickIntent({
    placeName: "Far Atlantic Island",
    placeScope: "country",
    countryCode: "XX",
    parent: "Europe",
    placeBbox: [10.0, -40.0, 11.0, -39.0],
    catalog: sampleCatalog,
  });
  assert.deepEqual(parentNoBox.selectedSlugs, []);

  // 10. Pass-3 P2-07: Zero-export cancellation with unconfirmed/absent Core MUST return a neutral
  //     stopped message and NEVER claim "shared Core confirmed ready"!
  const { formatAtlas19BatchCompletionMessage } = await import("../src/utils.ts");
  const zeroCancel = formatAtlas19BatchCompletionMessage({
    gameTarget: "ets2",
    requestedCount: 4,
    completed: 0,
    failed: 0,
    skippedUnavailable: 0,
    stoppedEarly: true,
    allowAutoInstall: false,
    coreConfirmedFresh: false,
    errors: [],
  });
  assert.equal(zeroCancel.outcome, "ok");
  assert.ok(!zeroCancel.message.includes("shared Core confirmed ready"));
  assert.ok(zeroCancel.message.includes("0/4"));

  const partialConfirmedStop = formatAtlas19BatchCompletionMessage({
    gameTarget: "ets2",
    requestedCount: 4,
    completed: 1,
    failed: 0,
    skippedUnavailable: 0,
    stoppedEarly: true,
    allowAutoInstall: false,
    coreConfirmedFresh: true,
    errors: [],
  });
  assert.ok(partialConfirmedStop.message.includes("shared Core confirmed ready"));
});

test("v0.17.0: Pure 1:19 presets, startup PBF hydration, delta WS matching, and delta status badges", async () => {
  const {
    formatUnixDateShort,
    isSameLocalPath,
    progressFrameMatchesActive,
    resolveDeltaStatusBadge,
    resolveStartupPbfHydration,
  } = await import("../src/utils.ts");

  // 1. Every built-in Atlas place defaults to ETS2/ATS 1:19 scale (`OneToNineteen`)
  assert.ok(
    ATLAS_PLACES.every((p) => p.recommendedScale === "OneToNineteen"),
    "All ATLAS_PLACES must use pure 1:19 scale in v0.17.0"
  );

  // 2. Startup hydration auto-detects cached planet-latest.osm.pbf on upgrade from <= v0.16.0
  const upgraded = resolveStartupPbfHydration({
    settings: {
      default_pbf_path: null,
      preferred_source_kind: "live",
      pbf_streams: 0,
      game_target: "ets2",
      theme: "dark",
      atlas19_auto_install_by_game: { ets2: true, ats: true },
    },
    effective_pbf_path: "C:\\Users\\Test\\pbf_cache\\planet-latest.osm.pbf",
    saved_pbf_missing: false,
  });
  assert.equal(upgraded.sourceKind, "pbf");
  assert.equal(upgraded.pbfPath, "C:\\Users\\Test\\pbf_cache\\planet-latest.osm.pbf");
  assert.ok(upgraded.notice?.includes("Auto-detected local .osm.pbf"));

  // 3. Startup hydration handles missing saved PBF gracefully with fallback cached file
  const missingWithFallback = resolveStartupPbfHydration({
    settings: {
      default_pbf_path: "D:\\old\\missing.osm.pbf",
      preferred_source_kind: "pbf",
      pbf_streams: 32,
      game_target: "ats",
      theme: "light",
      atlas19_auto_install_by_game: { ets2: false, ats: true },
    },
    effective_pbf_path: "C:\\cache\\germany-latest.osm.pbf",
    saved_pbf_missing: true,
  });
  assert.equal(missingWithFallback.sourceKind, "pbf");
  assert.equal(missingWithFallback.pbfPath, "C:\\cache\\germany-latest.osm.pbf");
  assert.equal(missingWithFallback.pbfStreams, 32);
  assert.equal(missingWithFallback.gameTarget, "ats");
  assert.equal(missingWithFallback.theme, "light");
  assert.ok(missingWithFallback.notice?.includes("auto-switched"));

  // 4. Explicit Demo preference stays Demo while keeping saved PBF remembered
  const explicitDemo = resolveStartupPbfHydration({
    settings: {
      default_pbf_path: "C:\\cache\\planet-latest.osm.pbf",
      preferred_source_kind: "demo",
      pbf_streams: 16,
      game_target: "ets2",
      theme: "dark",
      atlas19_auto_install_by_game: {},
    },
    effective_pbf_path: "C:\\cache\\planet-latest.osm.pbf",
    saved_pbf_missing: false,
  });
  assert.equal(explicitDemo.sourceKind, "demo");
  assert.equal(explicitDemo.offlineDemo, true);
  assert.equal(explicitDemo.pbfPath, "C:\\cache\\planet-latest.osm.pbf");

  // 5. Delta WS progress frames match active delta filename strictly
  assert.equal(
    progressFrameMatchesActive("pbf_delta:planet-latest.osm.pbf", null, null, false, "planet-latest.osm.pbf"),
    true
  );
  assert.equal(
    progressFrameMatchesActive("pbf_delta:other.osm.pbf", null, null, false, "planet-latest.osm.pbf"),
    false
  );
  assert.equal(
    isSameLocalPath("C:\\Maps\\Planet-Latest.osm.pbf", "c:/maps/planet-latest.osm.pbf"),
    true
  );
  assert.equal(formatUnixDateShort(1798329600), "2026-12-27");

  // 6. Delta status badge formatting across states
  const pending = resolveDeltaStatusBadge(null, {
    supported: true,
    pending_diffs: 3,
    est_download_mb: 285,
    delta_active: false,
    delta_bytes: 0,
    applied_diffs_total: 0,
    recommend_full_refresh: false,
  });
  assert.equal(pending.tone, "accent");
  assert.ok(pending.headline.includes("3 daily diffs"));

  const synced = resolveDeltaStatusBadge(null, {
    supported: true,
    pending_diffs: 0,
    est_download_mb: 0,
    delta_active: true,
    delta_bytes: 42_000_000,
    applied_diffs_total: 3,
    recommend_full_refresh: false,
    local_timestamp_unix: 1798329600,
  });
  assert.equal(synced.tone, "ok");
  assert.ok(synced.headline.includes("+3 daily diffs"));
  assert.ok(synced.detail.includes("2026-12-27"));

  const stale = resolveDeltaStatusBadge(null, {
    supported: true,
    cadence: "day",
    pending_diffs: 60,
    est_download_mb: 5700,
    delta_active: false,
    delta_bytes: 0,
    applied_diffs_total: 0,
    recommend_full_refresh: true,
  });
  assert.equal(stale.tone, "warn");
  assert.ok(stale.headline.includes("Full Redownload"));

  // 7. Pass-1 regressions: POSIX case-sensitive path compare (P2-04), hourly/minutely cadence (P2-05),
  //    outdated/lag headline + detail, and PBF generation key invalidating build freshness (P1-04)!
  const { computePbfGenerationKey, formatReplicationCadence } = await import("../src/utils.ts");
  assert.equal(isSameLocalPath("/data/Map.osm.pbf", "/data/map.osm.pbf", false), false);
  assert.equal(isSameLocalPath("/data/Map.osm.pbf", "/data/Map.osm.pbf", false), true);
  assert.equal(formatReplicationCadence("hour"), "hourly");
  assert.equal(formatReplicationCadence("minute"), "minutely");
  assert.equal(formatReplicationCadence("day"), "daily");

  const hourlyPending = resolveDeltaStatusBadge(null, {
    supported: true,
    cadence: "hour",
    base_bytes: 96_568_245_666,
    pending_diffs: 5,
    behind_hours: 5,
    outdated_summary: "5 hours behind: missing 5 hourly OSM updates covering roads & buildings.",
    est_download_mb: 20,
    delta_active: false,
    delta_bytes: 0,
    applied_diffs_total: 0,
    recommend_full_refresh: false,
  });
  assert.equal(hourlyPending.tone, "accent");
  assert.ok(hourlyPending.headline.includes("5h behind"));
  assert.ok(hourlyPending.headline.includes("5 hourly diffs"));
  assert.ok(hourlyPending.detail.includes("5 hourly OSM updates"));

  const genBefore = computePbfGenerationKey(
    {
      bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      delta_sequence: null,
      delta_bytes: 0,
    },
    null
  );
  // P2-03: Checking updates on an unchanged base MUST NOT spuriously mutate the generation key!
  const genAfterUnchangedCheck = computePbfGenerationKey(
    {
      bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      delta_sequence: null,
      delta_bytes: 0,
    },
    {
      base_bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      local_sequence: 5213,
      delta_bytes: 0,
    }
  );
  assert.equal(
    genBefore,
    genAfterUnchangedCheck,
    "Checking updates on an unchanged base without an active overlay MUST preserve the generation key (P2-03)"
  );
  const genServer = computePbfGenerationKey(
    {
      bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      delta_sequence: null,
      delta_bytes: 0,
      pbf_generation_key: "v2:1000:abcdef0123456789:0:0:-:0",
    },
    {
      base_bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      local_sequence: 5213,
      delta_bytes: 0,
      pbf_generation_key: "v2:1000:abcdef0123456789:0:0:-:0",
    }
  );
  assert.equal(genServer, "v2:1000:abcdef0123456789:0:0:-:0");
  const genAfter = computePbfGenerationKey(
    {
      bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: true,
      delta_sequence: 5219,
      delta_bytes: 4096,
    },
    null
  );
  assert.notEqual(
    genBefore,
    genAfter,
    "Applying or resetting a delta overlay MUST change the PBF generation key (P1-04)"
  );

  // P4-03: Reconciling stale deltaCheckResult against refreshed cached_pbfs discards superseded checks!
  const { reconcileDeltaCheckWithCachedPbfs } = await import("../src/utils.ts");
  const staleCheck = {
    path: "C:\\cache\\planet-latest.osm.pbf",
    base_bytes: 1000,
    base_timestamp_unix: 1700000000,
    delta_active: false,
    local_sequence: 5213,
    delta_bytes: 0,
    pbf_generation_key: "v2:1000:aaaa:0:0:-:0",
  };
  const sameCached = [
    {
      path: "c:/cache/planet-latest.osm.pbf",
      exists: true,
      bytes: 1000,
      base_timestamp_unix: 1700000000,
      delta_active: false,
      delta_sequence: null,
      delta_bytes: 0,
      pbf_generation_key: "v2:1000:aaaa:0:0:-:0",
    },
  ];
  assert.equal(
    reconcileDeltaCheckWithCachedPbfs(staleCheck, sameCached, true),
    staleCheck,
    "Matching refreshed generation keeps the active delta check"
  );
  const newerCached = [
    {
      ...sameCached[0],
      delta_active: true,
      delta_sequence: 5219,
      delta_bytes: 4096,
      pbf_generation_key: "v2:1000:aaaa:1:5219:bbbb:4096",
    },
  ];
  assert.equal(
    reconcileDeltaCheckWithCachedPbfs(staleCheck, newerCached, true),
    null,
    "Newer on-disk generation MUST discard stale delta check result (P4-03)"
  );

  // P5-01, P6-01 & P6-03: Late/ambiguous mismatch invalidates freshness & reconciles; restored missing file recovers!
  const { shouldAcceptDeltaCheckCompletion } = await import("../src/utils.ts");
  assert.deepEqual(
    shouldAcceptDeltaCheckCompletion(staleCheck, newerCached, true, 1, 2),
    { accept: false, invalidateFreshness: true, needsSettingsRefresh: true },
    "Ambiguous mid-check mismatch rejects check, blocks stale freshness, and triggers authoritative refresh (P5-01/P6-01)"
  );
  assert.deepEqual(
    shouldAcceptDeltaCheckCompletion(staleCheck, newerCached, true, 2, 2),
    { accept: true, invalidateFreshness: true, needsSettingsRefresh: true },
    "Check discovering a newer external generation within the same epoch invalidates freshness and triggers settings refresh (P6-01/P6-02)"
  );
  const missingCached = [{ ...sameCached[0], exists: false }];
  assert.deepEqual(
    shouldAcceptDeltaCheckCompletion(staleCheck, missingCached, true, 1, 2),
    { accept: true, invalidateFreshness: true, needsSettingsRefresh: true },
    "Successful check on a previously missing file recovers via settings refresh and invalidates stale freshness (P6-03)"
  );
});

test("v0.18.0: Street-View telemetry pills (Satellite Ground, Storefront Signs, Named Gantries, Turn Lanes, Tram Tracks, Max Grade)", async () => {
  const { summarizeValidationMetrics } = await import("../src/utils.ts");
  const pills = summarizeValidationMetrics({
    named_gantry_count: 16,
    aerial_ground_tiles: 4,
    aerial_ground_quads: 36400,
    storefront_fascia_count: 64,
    turn_lane_arrow_count: 28,
    tram_track_segments: 420,
    max_road_grade_pct: 11.5,
  });
  const byLabel = new Map(pills.map((p) => [p.label, p]));
  assert.equal(byLabel.get("Named Gantries")?.value, "16 portals");
  assert.equal(byLabel.get("Named Gantries")?.tone, "ok");
  assert.ok(byLabel.get("Satellite Ground")?.value.startsWith("4 tiles"));
  assert.equal(byLabel.get("Storefront Signs")?.value, "64 lit");
  assert.equal(byLabel.get("Turn Lanes")?.value, "28 arrows");
  assert.equal(byLabel.get("Tram Tracks")?.value, "420 segs");
  assert.equal(byLabel.get("Max Grade")?.value, "11.5%");
  assert.equal(byLabel.get("Max Grade")?.tone, "ok");

  const steepPills = summarizeValidationMetrics({ max_road_grade_pct: 22.4 });
  assert.equal(steepPills.find((p) => p.label === "Max Grade")?.tone, "bad");
  const warnPills = summarizeValidationMetrics({ max_road_grade_pct: 16.2 });
  assert.equal(warnPills.find((p) => p.label === "Max Grade")?.tone, "warn");
});

test("v0.18.0 P1-01: toggling satellite non-commercial imagery consent invalidates makeBuildKey", async () => {
  const { makeBuildKey } = await import("../src/utils.ts");
  const keyOff = makeBuildKey(
    "berlin_123456",
    [52.45, 13.3, 52.58, 13.5],
    "OneToOne",
    "Balanced",
    1,
    false,
    "",
    null,
    null,
    false,
    false,
    "none",
    [52.52, 13.4],
    "none",
    false
  );
  const keyOn = makeBuildKey(
    "berlin_123456",
    [52.45, 13.3, 52.58, 13.5],
    "OneToOne",
    "Balanced",
    1,
    false,
    "",
    null,
    null,
    false,
    false,
    "none",
    [52.52, 13.4],
    "none",
    true
  );
  assert.notEqual(
    keyOff,
    keyOn,
    "Changing includeNonCommercial (EOX satellite imagery consent) MUST invalidate build/export freshness"
  );
  // Default parameter matches explicit false
  const keyDefault = makeBuildKey(
    "berlin_123456",
    [52.45, 13.3, 52.58, 13.5],
    "OneToOne",
    "Balanced",
    1,
    false,
    "",
    null,
    null,
    false,
    false,
    "none",
    [52.52, 13.4],
    "none"
  );
  assert.equal(keyDefault, keyOff);
});
