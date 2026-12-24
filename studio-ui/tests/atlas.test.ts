import assert from "node:assert/strict";
import test from "node:test";
import { computeGridSlice, formatCustomPlaceName, slugify } from "../src/utils.ts";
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
