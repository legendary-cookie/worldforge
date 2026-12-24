import assert from "node:assert/strict";
import test from "node:test";
import {
  computeGridSlice,
  formatBytes,
  formatCustomPlaceName,
  normalizeBbox,
  parseWsMessage,
  scaleAwareClickBbox,
  slugify,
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
