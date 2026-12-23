# WorldForge v1 — Architecture & Design Specification

**Date:** 2026-12-23  
**Status:** Approved for Spec Review  
**Scope:** Local-first, \$0-cost, open-source real-world-to-game-mod studio (v1 targets **Euro Truck Simulator 2 / American Truck Simulator** + **Generic 3D / glTF**, with a modular plugin contract for future games).

---

## 1. Overview & Goals

WorldForge converts any real-world bounding box, city, country, or continent into a playable, visually rich, lightweight game mod using 100% free open geospatial datasets—running locally on the player's PC with zero cloud fees, zero project limits, and direct access to the player's installed game assets.

### Design Principles
1. **Local-first & \$0 cost:** All fetching, spatial compilation, 3D previewing, and mod packaging run on the user's machine. No paid map tiles, no cloud compute, no API keys required by default.
2. **Visual detail without bloat:** Prefer native, GPU-instanced game assets matched to real-world biome, climate, canopy height, and building metadata over heavy photogrammetry meshes.
3. **Engine-aware optimization:** Automatically apply LOD distance tiering, shadow-flag pruning, occlusion cut planes, and economy/city-count caps so generated regions run smoothly even on mid-range hardware.
4. **Universal IR + Plug-and-Play Exporters:** Separate geospatial ingestion/normalization (`geo-core`) from game-specific serialization (`plugins/*`) via a versioned on-disk **Universal World IR**.

---

## 2. System Architecture & Tech Stack

```text
  [ studio-ui ]  React + TypeScript + Vite + MapLibre GL JS (2D Picker) + Three.js (3D Preview)
        │  HTTP / WebSocket (localhost; Tauri v2-wrappable in post-v1)
        ▼
  [ wf-server ]  Native Rust Binary (Axum + Tokio + Rayon)
        │  Orchestrates wf-sources, wf-compiler, wf-export-gltf, and external plugins
        ▼
  [ World IR ]   Cached on-disk tiles (<project>/ir/v1/tiles/t+XXXX+YYYY/)
        │  Parquet + GeoTIFF + JSON manifest
        ▼
  [ plugins/* ]  Language-Agnostic CLI Exporters (probe / export / verify)
        ├── wf-export-gltf (Built-in Rust) → .glb (Three.js preview + Blender/Godot/Unity/Unreal)
        ├── exporter-scs   (C# + TruckLib) → ETS2 / ATS (.mbd + sectors + def/ + .scs mod)
        └── Future plugins (any language)  → BeamNG.drive, FS22/25, SnowRunner, Minecraft, PZ, etc.
```

### Core Rust Workspace (`geo-core`)
* **Runtime & Web:** `tokio`, `axum` (HTTP + WebSocket progress streaming), `rayon` (parallel tile compilation).
* **Geospatial & Geometry:** `osmpbf` (multithreaded `.osm.pbf` parsing), `object_store` + `parquet` + `arrow` (S3 HTTP range-reads for Overture GeoParquet), `tiff` + `png` (DEM/raster I/O), `geo`, `rstar` (R\*-tree spatial indexing), `earcutr` (polygon triangulation), `gltf-json` (`.glb` emission).

### Why Rust Core + C# `TruckLib` Plugin for ETS2/ATS
* **Rust** handles the CPU/IO-intensive geospatial pipeline (parsing country `.osm.pbf` extracts, S3 GeoParquet range-reads, R\*-tree snapping, mesh triangulation, and `.glb` generation) with a tiny memory footprint.
* **C# + `sk-zk/TruckLib`** is used for `exporter-scs` because `TruckLib` is the only actively maintained open-source library tracking SCS Software's evolving `.mbd` / `.base` / `.aux` binary formats. Isolating it behind the CLI plugin contract keeps `geo-core` 100% Rust and proves the multi-language plugin boundary.

---

## 3. 100% Free Data Stack & License Handling

Every data provider is modular, cached locally by tile, and grouped into three presets:
* **Fast:** OSM + Global 30m DEM + ESA WorldCover 10m.
* **Balanced (Default):** Fast + Overture Maps (Buildings, Places, Divisions) + Meta/WRI 1m Canopy Height + Köppen-Geiger Climate + ISRIC SoilGrids.
* **Ultra:** Balanced + National LiDAR auto-upgrade + OSM 3D/Infrastructure/Wikidata + Sentinel-2 ground tint + optional Mapillary/Panoramax street furniture.

| Layer | Free Source(s) | Fetch & Fallback Strategy |
| :--- | :--- | :--- |
| **Roads, rail, junctions, bridges, tunnels, water** | **OpenStreetMap** | Overpass API for `≤ 32 km` bboxes; Geofabrik `.osm.pbf` + `osmpbf`/`rayon` for regions/countries/continents |
| **Buildings, heights, parts, POIs, admin borders** | **Overture Maps** (AWS S3 GeoParquet: `buildings`, `building_part`, `places`, `divisions`, `transportation`) | Direct S3 HTTP range-reads via `object_store` + `parquet` with bbox row-group pruning |
| **Bare-earth terrain (DTM)** | **AWS Mapzen Terrarium** / **Copernicus GLO-30** (`s3://copernicus-dem-30m`) / optional **FABDEM** (non-commercial) → auto-upgrades to **0.5m–2m National LiDAR** (USGS 3DEP, UK DEFRA, FR IGN, NL AHN4, CH swissALTI3D) | Cascading tile-cached resolver; falls back cleanly to global 30m if local LiDAR is unavailable |
| **Landcover & biomes** | **ESA WorldCover 10m** COGs + OSM `landuse`/`natural` | Tile-cached COG read → unified surface/biome class IDs |
| **Tree height & canopy density** | **Meta / WRI Global Canopy Height** (`1m`, CC-BY 4.0, AWS S3 `--no-sign-request`) | Tile-cached read → `canopy.tif` |
| **Climate & soil/mud** | **Köppen-Geiger 1km** (CC-BY 4.0) + **ISRIC SoilGrids 250m** (CC-BY 4.0) | Tile-cached lookup → `environment.tif` |
| **Ground color & UI backdrop** | **Sentinel-2 L2A** (AWS Open Data) / optional **EOX Sentinel-2 Cloudless** (non-commercial) / **USGS NAIP** / **OpenAerialMap** | Low-res RGB tint channel in `environment.tif` + UI underlay |
| **Street furniture & landmarks** | OSM `traffic_sign`/`traffic_signals`/`street_lamp`/power pylons/wind turbines/gantries + **Wikidata** + optional **Mapillary / Panoramax** | Point-snapped to nearest road edge & heading via `rstar` |

### Attribution & License Guard
* Every exported mod automatically includes an `ATTRIBUTION.txt` listing the exact datasets and licenses used for that build.
* Selecting a non-commercial dataset (**FABDEM** or **EOX Sentinel-2 Cloudless**) triggers an explicit UI/CLI non-commercial notice and records the restriction in `manifest.json`.

---

## 4. Region, Country & Continent Scale Modes

All coordinates are projected into a **local Transverse Mercator / UTM** metric grid centered at the project origin `(lat0, lon0) → (0, 0)`, partitioned into **`4,000 m × 4,000 m`** tiles (`t+XXXX+YYYY`), matching ETS2 sectors 1:1.

1. **`1:1` Mode (City / Metro / Linked Region Grid):** Full road hierarchy, exact building footprints, micro-props. Large `1:1` areas are managed as linked multi-tile **Regions** exported tile-by-tile to avoid RAM spikes and Prism3D floating-point jitter.
2. **Compressed Scale Modes (`1:5`, `1:10`, `1:19` — Country / Continent):** Scales metric coordinates, prunes minor residential/service roads by scale budget, applies curvature-preserving `Douglas-Peucker` spline simplification, and consolidates dense urban blocks while preserving motorways, trunks, primary routes, and major interchanges.

---

## 5. Universal World IR (`ir/v1/`) Specification

```text
<project>/ir/v1/
├── manifest.json                 # schema_version, origin lat/lon, scale, tile_size_m (4000), tiles[], attribution[]
└── tiles/t+0000+0000/
    ├── elevation.tif             # Float32 bare-earth DTM + roadbed-carved heightmap (meters)
    ├── landcover.tif             # Uint8 unified biome/surface class IDs
    ├── canopy.tif                # Uint8 tree height (m) + canopy cover
    ├── environment.tif           # Biome + Köppen-Geiger climate + SoilGrids channels + low-res RGB tint
    ├── roads.parquet             # Smoothed polylines: class, lanes, width, surface, speed, z_layer, oneway
    ├── junctions.parquet         # Snapped nodes: degree, type (T/4-way/roundabout/ramp), connected edge angles
    ├── rails.parquet             # Railway centerlines, electrified flag, bridges/tunnels
    ├── water.parquet             # Rivers (centerline + width) and lakes/coastlines (polygons)
    ├── buildings.parquet         # Polygons + height_m, floors, roof_shape, roof_color, material, use, landmark
    ├── props.parquet             # Road-aligned signs, signals, lamps, guardrails, pylons, wind turbines, gantries
    └── economy_admin.parquet     # Country/region polygons, driving_side, route shields, cities, depots, fuel/rest/toll/ferry
```

### Deterministic Normalization Passes (`wf-compiler`)
1. **Roadbed Smoothing & Bridge/Tunnel Carving:** Smooths 30m-DEM noise, clamps road grades to truck-safe limits (`≤ 8–10%`), elevates `bridge` decks for vertical clearance, and carves smooth embankments.
2. **Intersection Clustering:** Collapses dual-carriageway OSM micro-nodes within a clustering radius into clean typed junctions.
3. **Building-to-Road Clearance:** Uses `rstar` to nudge/clip footprints clear of widened road corridors and align frontages parallel to adjacent streets.
4. **Biome & Detail Enrichment:** Fuses WorldCover + Köppen-Geiger + SoilGrids + OSM tags into consistent biome IDs.

---

## 6. Exporter Plugin Contract & v1 Exporters

### Plugin Contract (`plugins/<game>/plugin.json`)
Every external exporter implements three CLI subcommands, emitting structured JSON progress/results on `stdout` and diagnostics on `stderr`:
* `probe`: Detects local game installation, version, and owned DLCs; indexes native assets into a local cache.
* `export`: Reads `<project>/ir/v1/` + user overrides/presets and writes the game-ready mod.
* `verify`: Validates output structure, sector/asset references, and required metadata.

### `exporter-scs` (ETS2 & ATS — C# + `sk-zk/TruckLib`)
* **Asset Compatibility:** Scans local `base.scs`, `def.scs`, and DLC archives into a cached `AssetCatalog`. Defaults to **Base-Game-only** assets (zero DLC dependencies), with an optional **Use Owned DLC Regional Assets** toggle matched to climate/country.
* **Visual Detail:**
  * Maps `roads.parquet` onto native SCS `Road` Bezier splines with markings, guardrails, sidewalks, and lamps; snaps `junctions.parquet` to native `Prefab`s (decomposing awkward multi-leg OSM junctions into clean slip-road merges).
  * Sculpts `Terrain` profiles + `BezierPatch` hills from `elevation.tif`, paints materials from `environment.tif`, and scatters instanced vegetation from `canopy.tif`.
  * Places instanced native `Building`/`Model` assets; optionally extrudes batched per-sector `.pim`+`.pic` landmark meshes compiled headlessly via SCS Conversion Tools (`convert.cmd`).
  * Populates `economy_admin.parquet` + `props.parquet` (route shields, signals, rail crossings, wind turbines, pylons, borders, fuel/rest/toll/ferry, depots) while capping city counts per region to keep ETS2's cargo-market generator fast.
* **Lightweight Performance Engine:** 95%+ native asset instancing, auto-LOD distance tiers, sun-shadow flag pruning on minor props, automatic `rstar`-placed `CutPlane` occlusion items, and automated `eurotrucks2.exe -edit <region>` → `edit_build` → `edit_save` + `.scs` packaging into `Documents\Euro Truck Simulator 2\mod`.

### `wf-export-gltf` (Built-in Rust)
* Emits compact `.glb` per tile (quantized terrain mesh + biome/satellite tint, `earcutr`-triangulated 3D buildings with roof pitches/colors, road/rail ribbons, water planes, instanced tree/prop markers, multi-LOD support).
* Powers both the **Three.js 3D preview** in `studio-ui` and standalone exports for **Blender, Godot, Unity, and Unreal Engine**.

---

## 7. Local Studio UI, Monorepo Layout, Resilience & Verification

### `studio-ui` (React + TypeScript + Vite + MapLibre GL JS + Three.js)
1. **Region & Scale Picker:** Free MapLibre vector world map to search any city/country/continent, snap `4 km × 4 km` tiles or Region Grids, pick scale (`1:1`–`1:19`), and choose **Fast / Balanced / Ultra** presets.
2. **2D/3D Inspector & Overrides:** Inspect compiled layers over satellite/vector underlays, tweak smoothing/junctions/biomes, and orbit the live Three.js `.glb` preview.
3. **Exporter & Packaging Panel:** Runs `probe`, toggles Base-Game vs. Owned DLCs and Performance Tier (**Ultra-Light / Balanced / High Detail**), streams WebSocket progress, and packages `.scs` / `.glb`.

### Monorepo Layout
```text
worldforge/
├── Cargo.toml
├── crates/
│   ├── wf-ir/              # World IR schema, Parquet/GeoTIFF I/O, validation
│   ├── wf-sources/         # Free data fetchers + local tile cache
│   ├── wf-compiler/        # Projection, smoothing, clustering, clearance, scale pruning
│   ├── wf-export-gltf/     # Built-in Rust .glb exporter
│   └── wf-server/          # Axum HTTP/WS server + CLI (`wf`) + plugin orchestrator
├── plugins/
│   └── exporter-scs/       # C# (.NET) plugin wrapping sk-zk/TruckLib
├── studio-ui/              # React + TypeScript + MapLibre GL JS + Three.js
└── docs/superpowers/specs/ # Design & plugin specifications
```

### Resilience & Verification
* **Resilience:** Optional enrichers fall back cleanly to global base layers on missing coverage/errors; tile-by-tile disk caching makes large builds resumable; `exporter-scs probe` checks ETS2/ATS version compatibility against `TruckLib` before exporting.
* **Verification:**
  * `cargo test`: Deterministic fixture tests for projection, grade clamping, bridge clearance, junction clustering, building clearance, scale pruning, IR round-trip I/O, and `.glb` schema validation.
  * `dotnet test`: `TruckLib` round-trip deserialization verifying UIDs, node/prefab links, LOD/cut-plane flags, and `def/` files.
  * **Live E2E Smoke Test:** Start `wf-server` + `studio-ui` on an ephemeral localhost port, compile a `4 km × 4 km` test region end-to-end, verify `.glb` preview rendering, and verify `.scs` mod output.

---

## 8. Scope Boundaries & Post-v1 Roadmap

Deferred out of v1 to keep the initial release focused and shippable:
* **Tauri v2 desktop wrapper** (wrapping `wf-server` + `studio-ui` into a single `.exe`/`.dmg`).
* **Additional game exporter plugins:** BeamNG.drive, Farming Simulator 22/25, SnowRunner/RoadCraft, Minecraft, Project Zomboid, Command & Conquer: Generals, Assetto Corsa, Cities: Skylines II.
* **Local AI asset/texture generation** (optional local Stable Diffusion / procedural material synthesis).
