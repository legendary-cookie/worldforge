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
import { computeSectorGrid, mergePlaceBboxes } from "../src/data/atlas.ts";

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
