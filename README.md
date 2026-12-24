# WorldForge Studio

**Open-source, local-first, $0-cost real-world-to-game-mod studio** (replicating and extending MapToPlay).

Convert any real-world city, region, country, multi-country combo, continent, or Planet Earth selection into playable, lightweight, visually detailed game mods using 100% free open geospatial datasets—running locally on your PC with zero cloud fees or project limits.

---

## What's New in v0.4.0 (Playable SCS Road Graphs, Upgraded Multi-Game Exporters & Studio UX)

- **Playable ETS2 / ATS Exporter (`plugins/exporter-scs`)**:
  - **Zero UTF-8 BOM** across all generated `.sii` and `.sui` files (`UTF8Encoding(false)`), preventing SCS `@include` parse errors.
  - **Authentic European/American Base Assets**: Excluded cross-game ATS/Academy/PoC/machinery tokens (`ne_*`, `ut_*`, `az_*`, `aca_*`, `poc_*`, asphalt plants) on ETS2, fixed real `amsterdam_port` ferry terminals, base `service` & `gasstation_small` fuel stations, distinct urban roads (`un11_sw`), meadow terrain, and European forest vegetation (`v2_1`), with single-session cached HashFS prefab loading.
  - **Real TruckLib Road-Graph Connectivity**: Starter Hub (Crossroad + Garage + Service), Company Depots, and OSM Fuel/Rest Stations splice directly into real OSM road segments (`TrySplitRoadWithCrossroad` / open-endpoint `INode` merging), verified via post-`Map.Open` BFS reachability (`StarterHubConnectedToRoadGraph`).
  - **Calibrated `def/map_data.sii`** using verified ETS2 1.58 schema fields (`road_color`, `zoom_uplift[0..7]`, dynamic `ui_map_center`), polygon-clipped water patches, and gentle `-0.35m` roadbed transitions.
- **Geospatial, Compiler & glTF Upgrades**:
  - Filtered non-drivable OSM highways (`footway`/`cycleway`/`steps`/`construction`), preserved railways in `.osm.pbf`, extracted fuel/rest POIs and real OSM `landuse`/`natural` polygons, added `CopernicusGlo30Provider` + Terrarium z13 on `Ultra`, and populated Nominatim `country_code` for one-click Geofabrik downloads.
  - Upgraded compiler with true 3D RDP hillcrest preservation, tunnel offsets (`z_layer < 0`), post-reconcile grade clamping, smooth cosine embankment feathering, tile-salted sparse building IDs, post-compile telemetry counts, and cancellable builds.
  - Upgraded `wf-export-gltf` with baked `NORMAL` attributes, biome + elevation `COLOR_0` vertex colors, named layer nodes (`terrain`, `water`, `roads`, `rails`, `buildings`), boundary-exact LOD1 meshes, and full multi-tile stitched `preview-world.glb` / `"__all__"` export.
- **Game-Ready Secondary Exporters**:
  - **Minecraft 1.21**: Selectable `1`/`2`/`4`/`8` m/block multi-region (`r.X.Z.mca`) Anvil export, full 24 sections (`-4..19`), `isLightOn: 0b`, accurate `OCEAN_FLOOR` / `MOTION_BLOCKING_NO_LEAVES` heightmaps, Nether/End stubs + `structure_overrides: []`, landcover-mapped biomes, and hollow level-roofed buildings with windows.
  - **BeamNG.drive**: Exact `TER_SIZE - 1` `squareSize`, `Forest` + `ScatterSky` + `WaterPlane`, Earcut-triangulated CCW Collada `.dae` buildings (`TSStatic`), full-map tree scatter, and PBR v1.5 terrain materials.
  - **Farming Simulator 25**: `descVersion="95"`, `FSBaseMission`, generated `icon.png`, fixed relative `maps/map.i3d` paths, scaled `1025×1025` DEM, road/forest/farmland weight maps, and `farmlands.xml`.
- **Studio UI & Security Hardening**:
  - Split `studio-ui` main JS bundle by **82.4%** (`1,953 kB -> 343 kB`) via lazy `Viewport3D` / Three.js + MapLibre chunking and trimmed font subsets.
  - Added **Saved Projects Manager** (`GET`/`DELETE /api/projects` with symlink/NTFS-junction rejection & build-lock exclusion), interactive **Draw Box** + scale-aware map click, **Multi-Tile Stitched 3D Preview** with per-layer visibility toggles, **Progress Bar + Build Cancellation + Activity Log Drawer**, **Minecraft Scale Selector**, and **One-Click "Export for HaulPack" (`.haulpack.json`)** bridge.

## What's New in v0.3.3 (Security, Geospatial, Compiler & Exporter Hardening)

- **Dependency & Security Hardening**:
  - Upgraded `zip` to `9.10`, `arrow`/`parquet` to `60.2`, `rstar` to `0.14`, and `osmpbf` to `0.3.8`; unified `wf-exporters` workspace metadata.
  - Cleaned stale `.NET` build/dist outputs so only `Snappier 1.3.1` ships in `plugins/exporter-scs/dist`.
  - Added per-session random 32-byte hex auth token (`X-WF-Token` on all `POST` endpoints, `?token=` on WebSocket), injected via `<meta name="wf-token">` / Tauri `initialization_script`.
  - Tightened CORS to exact bound `http://127.0.0.1:<port>` + Tauri origins, enabled a strict Tauri Content Security Policy, rejected invalid `game_target` with `HTTP 400`, and served a diagnostic HTML page if bundled UI assets are missing.
- **Geospatial, OSM, Elevation & Compiler Fixes**:
  - Added `LocalProjector::new_for_span` switching smoothly to local scale-matched Web Mercator for wide continental/global spans (`> 12°`).
  - Added `origin_sw_lat`/`origin_sw_lon` to `WorldManifest`; switched `TerrariumHttpProvider` to a reused timeout-bounded HTTP client with bilinear sampling, latitude/longitude clamping, and shared multi-tile projector sampling (`sample_elevation_grid_with_projector`).
  - Added endpoint-chaining `assemble_multipolygon_rings`, bbox node pre-filtering & multipolygon relation parsing in `read_osm_pbf_bbox`, unit-aware `maxspeed`/`height`/`lanes`/`oneway=-1`/`driving_side` parsing, normalized slope & full polygon/river landcover rasterization, versioned Overpass cache keys, atomic disk writes, and `/api/sources/geofabrik/supported` covering `US`/`CA`/`AU`/`BR`/`CN`.
  - Fixed perpendicular building clearance, landcover-aware sparse synthesis, mid-way T-junction detection, post-DEM-smooth road resampling, bidirectional road grading with endpoint reconciliation, segment-interpolated roadbed carving, multi-tile border edge synchronization, and unique concurrent staging directories.
- **Server, Exporters & Studio UI**:
  - Deduplicated multi-tile Overpass features with 250 ms pacing, offloaded blocking work to `spawn_blocking`, switched `.scs` SHA-256 verification to streaming 64 KiB reads, wrote `preview.glb` atomically, and added dynamic Windows Registry/VDF discovery for Documents & Steam libraries.
  - Upgraded `wf-export-gltf` (water + rails layers, bilinear buildings, `export_tile_glb_bytes`), **BeamNG** (binary `.ter` v9, `MissionGroup`/`Sun`, `road_asphalt_2lane`, `forest/` NDJSON + `managedItemData.json`), **Minecraft 1.21** (`Version`/`WorldGenSettings`/`yPos: -4`/`Heightmaps`/`snowy: false`, per-cell building heights, recessed water), **FS25** (XML escaping + `TerrainTransformGroup` + `map.xml`), and **SCS** (dynamic ETS2/ATS catalog search across `base_map`/`base_share`/`base`, node snapping, coastal-only ferry ports with `Ferry.Add`, tightened EU borders + `ResolveAtsState`, unique `.wf_c{idx}` company units, `perfTier`-scaled BezierPatch grids `8/12/16`, rails/rivers).
  - Hardened Studio UI with auth token wiring, collision-free `slugify`, separated `builtProjectId`, honest DEM fallback status, `AbortController` search, WS backoff reconnect, backend-matched `MapPicker` grid + offline fallback style, persistent `Viewport3D` with full GPU disposal, and Node unit tests.
  - **Cartographic Observatory Studio UI Overhaul**: Dual **Dark Observatory** + **Daylight Atlas** live themes anchored by Survey Teal (`#2DD4BF`), deep cartographic `Fiord` default basemap with live `Fiord | Obsidian | Light | Atlas` switcher preserving selection/sector overlays, zero-rerender lat/lon cursor readout, collapsible frosted-glass HUD panels, 2-phase `Build World` / `Export Mod` inspector with visual coverage bar and sticky action footer, and ACES filmic 3-point lit 3D preview viewport with camera/grid/lighting controls.

## What's New in v0.3.2 (Playability & Integrity Hardening)

- **Mandatory Pre-Install Archive Integrity Verification**:
  - `install-ets2` and `launch-ets2-editor` now require a valid `.scs.meta.json` integrity receipt matching project ID, target game, DLC mode, and performance tier, verify ZIP header magic and exact **SHA-256** checksum before touching the destination `mod/` folder, stage copies to `.tmp` with post-copy checksum verification, propagate backup failures, and restore `.bak` automatically on write failure.
  - Changing export performance tier or DLC mode in Studio UI immediately disables Copy/Launch until re-exported.
- **Complete Cache Validation & Atomic Batch Publishing**:
  - `wf-ir` exports the canonical 13-file `TILE_OUTPUT_FILES` inventory directly alongside its writers (including `props.parquet`, `elevation.f32`, and `landcover.u8`).
  - `wf-compiler` hashes all persisted features including full `props` and `junctions`, stages all dirty tiles in `.staging_batch`, validates completeness, and swaps tiles + `manifest.json` atomically with `.prev_batch` rollback so interrupted builds never mix revisions.
- **Compressed Mountain Terrain Vertical Scaling & Slope Relaxation**:
  - Added proportional vertical relief compression (`ScaleMode::vertical_divisor`) and iterative `smooth_terrain_dem` (`<= 65%` max rock cliff) before `<= 8%` road grading so mountainous regions (e.g. Liechtenstein at `1:5`) remain smooth and drivable instead of producing `>100%` vertical walls.
- **Honest Per-Tile Coverage & DEM Attribution**:
  - `sample_elevation_grid_tracked` uses exact inverse Transverse Mercator (`LocalProjector::unproject`) and tracks whether live Terrarium elevation actually succeeded (never attributing flat fallbacks to Terrarium).
  - Partial Overpass tile failures are returned in `failed_tiles` + `partial_coverage_warning` and surfaced as an explicit warning banner in the UI.

## What's New in v0.3.1 (Stability & Integrity Release)

- **Fixed Packaged Desktop White Screen**: Corrected Tauri v2 `resources` directory mapping in `crates/wf-desktop/tauri.conf.json` so `studio-ui/dist/assets/*` preserves its exact directory hierarchy, and added startup bundle validation (`is_valid_ui_dist`) in `paths.rs`.
- **Fixed GitHub Actions CI & Security Vulnerability**:
  - Installed Tauri v2 Linux system dependencies (`libglib2.0-dev`, `libwebkit2gtk-4.1-dev`, etc.) and added a Windows desktop CI matrix verifying packaged `studio-ui/dist/assets/*.js` output.
  - Pinned `Snappier 1.3.1` in `WorldForge.ExporterScs.csproj` to resolve `GHSA-pggp-6c3x-2xmx` (`NU1903`).
  - Added headless mock catalog support for `.NET` unit tests while keeping strict game-installation verification enabled by default in CLI exports.
- **Strict ETS2 / ATS Target Isolation**:
  - `GameProbe`, `AssetCatalog`, `ScsMapBuilder`, and `ModVerifier` now propagate `--game ets2|ats` end-to-end without falling back to the opposite game.
  - Exported archives are stored separately as `<project>_ets2.scs` and `<project>_ats.scs` with SHA-256 `.meta.json` receipts, and `ModVerifier` round-trip validates directly from the packaged `.scs` archive.
  - Pre-existing mods in `Documents/<Game>/mod/` are backed up to `.bak` before replacement.
- **Complete SHA-256 Content Cache & Atomic Tile Staging**:
  - `wf-compiler` now hashes every raster pixel and every vector attribute/vertex (building heights, middle road vertices, rails, water, economy) and verifies the complete 10-file tile inventory before skipping.
  - Tiles stage to `.tmp` directories and `manifest.json` is written only after compilation succeeds.
- **Source Integrity, Honest Presets & UX Guards**:
  - Switching geographic selections automatically clears stale `.osm.pbf` paths; empty PBF intersections return `HTTP 422` instead of silently reporting an empty live build.
  - Live Overpass failures return `HTTP 502` instead of silently substituting synthetic demo data.
  - `Fast` (`64×64` DEM + major roads), `Balanced` (`96×96` DEM + full OSM), and `Ultra` (`128×128` DEM + full OSM) now produce genuinely distinct builds; unimplemented providers and the non-commercial placeholder toggle were removed from the UI.
  - Renamed `Planet Earth` to `Earth — Regional Preview`, added explicit coverage % warnings, fixed strip-grid sector budgeting (`1×8` with budget 4 uses 4 tiles), and preserved independent width/depth extents in rectangular multi-tile BeamNG/Minecraft exports.
  - Export/Install/Launch buttons are disabled until a fresh matching build/export exists, and plugin probes report each exporter's actual name.

## What's New in v0.3.0

- **ETS2 + ATS Full Standalone Mod Pipeline**:
  - Target selector for **Euro Truck Simulator 2** and **American Truck Simulator** (`--game ets2|ats`, auto-probing Steam `base.scs` / `def.scs`).
  - **Real Country Borders** (`IsCountryBorder`, `BackwardCountry`, `ForwardCountry`) resolved against actual `country_id` values parsed from `def/country/*.sui` inside `def.scs`.
  - **Ferry Ports & Connections** (`prefab.191` port prefabs + `def/ferry/*.sui` + `def/ferry/connection/*.sii` when multiple cities exist).
  - **Playable Economy & World Map**: Company cargo depots (`prefab.31` `tradeaux` + `def/company/{company}/editor/{city}.sii`), starter buyable `Garage` (`IsBuyPoint = true`), `Service` repair station, and mandatory standalone `def/map_data.sii`.
  - **Lightweight Performance Optimization**: Ramer-Douglas-Peucker (`RDP`) spline simplification (`1.5–14.0 m` scale-matched epsilon) + `ViewDistance` culling on buildings and terrain patches.
- **Multi-Country, Multi-Continent & Planet Earth Atlas**: Combine multiple countries/continents in the 2D MapLibre Atlas with live merged bounding-box chips, or pick the **Planet Earth** preset (`1:19`).
- **Geospatial & Exporter Hardening**:
  - Removed the `1.0°` geographic fetch cap; per-tile OSM & Terrarium DEM bounds now use exact inverse Transverse Mercator (`proj.unproject`).
  - Added Overpass multipolygon relation fetching (`relation["natural"="water"]`, `relation["building"]`) and railway ingestion (`read_osm_pbf_bbox` + tile clipping into `tv.rails`).
  - Upgraded **Minecraft Java** Anvil export from `256×256` to a full `512×512` (`32×32` chunks = `1024` chunks = 1 complete Anvil region `r.0.0.mca`, 4× sharper).
  - Fixed **BeamNG.drive** multi-tile coordinate alignment (`size`, `position`, `squareSize`, `maxHeight`, spawn, roads, and forest items all derive from `world.world_size_m` and terrain vertical datum).
  - Strict exact localhost/Tauri CORS origin validation, SHA-256 content-hashed `.tile_hash` cache invalidation, and strictly accurate `ATTRIBUTION.txt` (only attributing datasets actually fetched).

---

## Architecture

- **`crates/wf-ir`**: True WGS-84 Local Transverse Mercator projection (`project` / `unproject`), `ir/v1` Universal World IR schema, and Parquet + GeoTIFF I/O.
- **`crates/wf-sources`**: Free data fetchers (OpenStreetMap Overpass + streaming Geofabrik `.osm.pbf`, AWS Mapzen Terrarium DEM cascade, disk cache, and strict `ATTRIBUTION.txt` collector).
- **`crates/wf-compiler`**: Parallel `rayon` tile compiler with SHA-256 content caching, scale pruning (`1:1`–`1:19`), RDP road spline simplification, grade clamping & roadbed carving, `rstar` junction clustering, and sparse-region building synthesis.
- **`crates/wf-export-gltf`**: Built-in Rust GLB 2.0 exporter with terrain LODs, road ribbons, `earcutr`-triangulated 3D buildings, and `ATTRIBUTION.txt`.
- **`crates/wf-exporters`**: Built-in multi-tile stitched Rust exporters for **BeamNG.drive (`.zip`)**, **Farming Simulator 22/25 (`.zip`)**, and **Minecraft Java Edition 1.21 (`.zip` Anvil `512×512` `r.0.0.mca` + `level.dat`)**.
- **`crates/wf-server`**: Axum HTTP/WebSocket server, `wf` CLI, Geofabrik `.osm.pbf` downloader, strict local CORS, and plugin orchestrator (`plugins/*/plugin.json`).
- **`plugins/exporter-scs`**: Self-contained C# / `.NET 10` plugin wrapping `sk-zk/TruckLib 0.5.4` (SCS Map Format `907`) for ETS2 & ATS.
- **`studio-ui`**: React + TypeScript + MapLibre GL JS (multi-select Continent/Country/Region/City/Earth atlas) + Three.js (live `.glb` 3D tile preview).

---

## Exporter Maturity & Honest Status

| Exporter | Status | What's Implemented | Current Limitations |
| --- | --- | --- | --- |
| **ETS2 / ATS (`.scs`)** | **Beta** | Standalone `.mbd` module, BOM-free SII/SUI, calibrated ETS2 1.58 `def/map_data.sii`, authentic base buildings/roads/vegetation, road-graph-connected Starter Hub/Company Depots/Fuel Stations (BFS-verified after `Map.Open`), clipped water, country borders, coastal ferry ports, `--dlc-mode`, and `.haulpack.json` bridge. | Recommended one-time `edit_build` + `edit_save` in ETS2/ATS Map Editor to rebuild SCS binary navigation/routing caches. |
| **glTF / GLB (`.glb`)** | **Beta** | Single-tile and multi-tile stitched `world.glb`, baked vertex normals, biome/elevation vertex colors, named layer nodes (`terrain`, `water`, `roads`, `rails`, `buildings`), boundary-exact LOD0/LOD1. | Flat vertex-colored PBR (no procedural raster texture atlases yet). |
| **BeamNG.drive (`.zip`)** | **Alpha+** | Multi-tile binary `.ter` v9, exact `squareSize`, `DecalRoad`, `Forest` + full-map scatter, `ScatterSky`, `WaterPlane`, Earcut Collada `.dae` buildings (`TSStatic`), PBR v1.5 materials. | Not yet verified inside BeamNG.drive runtime. |
| **Minecraft Java (`.zip`)** | **Beta** | Multi-region Anvil `r.X.Z.mca` (`1`/`2`/`4`/`8` m/block), 24 sections (`-64..319`), 1.21 `level.dat` (DataVersion `3953`, Nether/End stubs, `structure_overrides: []`), biomes, hollow level-roofed buildings with windows, accurate `OCEAN_FLOOR`. | Capped at `4×4` regions (`2048×2048` blocks) per export; test in a dedicated world save first. |
| **Farming Simulator 25 (`.zip`)** | **Alpha** | `modDesc.xml` (`descVersion="95"`, `FSBaseMission`), generated `icon.png`, `1025×1025` DEM, fixed relative `maps/map.i3d`, asphalt/grass/forest/farmland weight maps, `farmlands.xml`. | Experimental Giants Editor scaffold; building positions are `TransformGroup` anchors (no custom `.i3d` building meshes or `.gdm` binary density maps yet). |

**Active Data Sources:** OpenStreetMap (Overpass API / streaming Geofabrik `.osm.pbf`) + AWS Mapzen Terrarium DEM + procedural sparse-region roadside building synthesis. (`ATTRIBUTION.txt` lists **only** the datasets actually downloaded in each build.)

---

## Quick Start

### 1. Build `studio-ui`
```bash
pnpm --dir studio-ui install
pnpm --dir studio-ui build
```

### 2. Build `plugins/exporter-scs` (Requires .NET 10 SDK)
```bash
dotnet publish plugins/exporter-scs/src/WorldForge.ExporterScs.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -o plugins/exporter-scs/dist
```

### 3. Launch WorldForge Studio (Native Desktop App)
```bash
cargo run --release -p wf-desktop
```

### 4. Or Launch as Local Web Server
```bash
cargo run -p wf-server -- serve --addr 127.0.0.1:4173
```
Open `http://127.0.0.1:4173` in your browser.

### 5. Playing Generated ETS2 / ATS Mods
1. Click **Install to ETS2/ATS `mod/`** (or copy `<project>.scs` into `Documents\Euro Truck Simulator 2\mod\` or `Documents\American Truck Simulator\mod\`).
2. Create a **New Profile** in ETS2/ATS, enable the mod in **Mod Manager**, and set **Playing Module** to `<project>.mbd` (never conflicts with base Europe/USA or ProMods!).
3. *(Recommended)* Run a one-time recompute in the SCS Map Editor (`-edit <project>` → `edit_build` → `edit_save`) so ETS2/ATS builds its binary GPS navigation and routing caches.
