# WorldForge Studio

**Open-source, local-first, $0-cost real-world-to-game-mod studio** (replicating and extending MapToPlay).

Convert any real-world city, region, country, multi-country combo, continent, or Planet Earth selection into playable, lightweight, visually detailed game mods using 100% free open geospatial datasets—running locally on your PC with zero cloud fees or project limits.

---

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
| **ETS2 / ATS (`.scs`)** | **Beta** | Standalone `.mbd` module, `def/map_data.sii`, `BezierPatch` terrain, `.pmd`-verified buildings, bridges, guardrails, junctions, country borders, ferry ports, company depots, `Garage`, `Service`, `--dlc-mode`. | Recommended one-time `edit_build` + `edit_save` in ETS2/ATS Map Editor to rebuild SCS binary navigation/routing caches; in-game truck driving on v0.3.0 has not yet been automated via Steam. |
| **glTF / GLB (`.glb`)** | **Beta** | Multi-material terrain mesh, road ribbons, extruded 3D buildings, LOD0/LOD1. | Exports per-tile `.glb`. |
| **BeamNG.drive (`.zip`)** | **Alpha** | Multi-tile stitched 16-bit heightmap, aligned `DecalRoad` splines, terrain materials, landcover-driven forest items. | Experimental; not yet verified inside BeamNG.drive runtime. |
| **Minecraft Java (`.zip`)** | **Alpha** | Full `512×512` (`32×32` chunks, `1024` chunks) Anvil `r.0.0.mca` + `level.dat` (DataVersion `3953`), polygon buildings, roads, water. | Fixed to single `r.0.0.mca` region; test in a separate world save first on newer Minecraft versions. |
| **Farming Simulator 22/25 (`.zip`)** | **Experimental** | `modDesc.xml`, 513×513 DEM, companion XMLs, road/grass weight maps. | Minimal `.i3d` terrain node; does not yet generate full FS25 road meshes or placeable buildings. |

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
