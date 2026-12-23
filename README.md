# WorldForge

**Open-source, local-first, \$0-cost real-world-to-game-mod studio** (replicating and extending MapToPlay).

Convert any real-world city, region, country, or continent into playable, lightweight, visually detailed game mods using 100% free open geospatial datasets—running locally on your PC with zero cloud fees or project limits.

---

## Architecture

- **`crates/wf-ir`**: Local Transverse Mercator projection, `ir/v1` Universal World IR schema, and Parquet + GeoTIFF I/O.
- **`crates/wf-sources`**: Free data fetchers (OpenStreetMap Overpass/PBF, AWS Mapzen Terrarium DEM cascade, disk cache, and automatic `ATTRIBUTION.txt` + non-commercial license guard).
- **`crates/wf-compiler`**: Parallel `rayon` tile compiler with 4 deterministic normalization passes (road grade clamping & bridge elevation, `rstar` junction clustering, building-to-road clearance, and scale pruning for `1:1`–`1:19`).
- **`crates/wf-export-gltf`**: Built-in Rust GLB 2.0 exporter with terrain LODs, road ribbons, `earcutr`-triangulated 3D buildings, and `ATTRIBUTION.txt`.
- **`crates/wf-exporters`**: Built-in Rust exporters for **BeamNG.drive (`.zip`)**, **Farming Simulator 22/25 (`.zip`)**, and **Minecraft Java Edition 1.21 (`.zip` Anvil `.mca` + `level.dat`)**.
- **`crates/wf-server`**: Axum HTTP/WebSocket server, `wf` CLI, Geofabrik `.osm.pbf` downloader, and plugin orchestrator (`plugins/*/plugin.json`).
- **`plugins/exporter-scs`**: Self-contained C# / `.NET 10` plugin wrapping `sk-zk/TruckLib 0.5.4` to probe local ETS2/ATS installs, sculpt `8×8` `BezierPatch` terrain, place `.pmd`-verified 3D buildings, bridges, guardrails, junction prefabs, and a starter `Garage` + `Service` hub into `.scs` archives.
- **`studio-ui`**: React + TypeScript + MapLibre GL JS (2D Continent/Country/Region/City atlas) + Three.js (live `.glb` 3D tile preview).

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

---

## Exporter Maturity & Data Sources

| Exporter | Status | Notes |
| --- | --- | --- |
| **ETS2 / ATS (`.scs`)** | **Beta** | `BezierPatch` terrain, `.pmd`-verified buildings, bridges, guardrails, junction prefabs, starter `Garage` + `Service`. |
| **glTF / GLB (`.glb`)** | **Beta** | Multi-material terrain mesh, road ribbons, extruded 3D buildings, LOD0/LOD1. |
| **BeamNG.drive (`.zip`)** | **Alpha** | 16-bit heightmap, `DecalRoad` splines, terrain materials, landcover-driven forest items. |
| **Minecraft Java (`.zip`)** | **Alpha** | 16-section Anvil chunks with `block_states` palette, roads, and extruded brick buildings. |
| **Farming Simulator 22/25 (`.zip`)** | **Experimental** | `modDesc.xml`, 513×513 DEM, companion XMLs, and road/grass weight maps. |

**Active Data Sources:** OpenStreetMap (Overpass / Geofabrik `.osm.pbf`) + AWS Mapzen Terrarium DEM + procedural sparse-region roadside building synthesis. (`ATTRIBUTION.txt` records only the datasets actually used in each build.)

### 3. Launch WorldForge Studio (Native Desktop App)
```bash
cargo run --release -p wf-desktop
# Or run the compiled native executable directly:
.\target\release\worldforge-studio.exe
```

### 4. Or Launch as Local Web Server
```bash
cargo run -p wf-server -- serve --addr 127.0.0.1:4173
```
Open `http://127.0.0.1:4173` in your browser.

### 4. Finalizing ETS2 Maps
Programmatically generated `.mbd` maps require a one-time recompute pass in the ETS2 Map Editor before driving:
```bash
eurotrucks2.exe -edit <project_id>
# In editor console: edit_build -> edit_save
```
