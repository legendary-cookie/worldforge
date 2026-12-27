# WorldForge Studio

**Open-source, local-first, $0-cost real-world-to-game-mod studio** (replicating and extending MapToPlay).

Convert any real-world city, region, country, multi-country combo, continent, or Planet Earth selection into playable, lightweight, visually detailed game mods using 100% free open geospatial datasets—running locally on your PC with zero cloud fees or project limits.

---

## What's New in v0.17.0 ("1-Click Incremental `.osc.gz` Delta Updates, Pure 1:19 Studio UI & Permanent Local PBF Memory Edition" — Update Your 90 GB Planet PBF with Tiny Daily Diffs, Exact Lag & Outdated Breakdown, Zero Multi-Scale Clutter & Persistent `settings.json` Across Updates)

**Keep your `89.94 GB` `planet-latest.osm.pbf` (or any Geofabrik extract) up to date in minutes instead of re-downloading 90 GB**, enjoy a clean **pure `1:19` ETS2/ATS-native Studio UI** with all legacy `1:1` / `1:5` / `1:10` / `1:50` / `1:100` / `1:250` scale clutter and `Auto Fit` shrinking removed, and never lose track of your saved Local `.osm.pbf` location across restarts, app updates, or map clicks. Upgrades cleanly **in-place** over `v0.16.0` (all saved projects, Atlas registries, and downloaded `.osm.pbf` extracts preserved).

- **1-Click Incremental `.osm.pbf` Delta Updates + Exact Lag & Outdated Breakdown (`crates/wf-sources/src/pbf_delta.rs`, `osm.rs`, `api.rs`, `studio-ui`)**:
  - **Zero-Touch Sidecar Overlay (`<pbf>.wfdelta.g<hex>.bin` + `<pbf>.wfdelta.meta.json`)**: Inspects the embedded `OSMHeader` replication timestamp/sequence of any Planet OSM or Geofabrik `.osm.pbf` in ~4 seconds without touching the base file, queries upstream daily/hourly/minutely `state.txt` (allowlisting Planet S3 & Geofabrik redirects), fetches ONLY the missing `.osc.gz` OsmChange diffs (~95 MB/day for Planet Earth instead of 89.94 GB — 99%+ bandwidth savings), and merges creates/modifies/deletes seamlessly during every PBF build via `PbfDeltaOverlay`.
  - **Exact Lag & What-Is-Outdated Reporting**: Clearly shows how many days/hours and daily/hourly/minutely diffs your local `.osm.pbf` is behind, the snapshot date span (`YYYY-MM-DD → YYYY-MM-DD`), estimated delta MB vs full GB size, what OSM edits are missing (new/edited roads, junctions, speed limits, buildings & place names), and post-apply node/way/removal counts.
  - **Crash-Atomic Publication & Hardened Integrity**: Uses Win32 `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows and required parent-directory `sync_all()` gating on Unix before garbage-collecting superseded generation binaries (strictly allowlisted sidecar filenames), CSPRNG collision-safe `create_new` file creation, shared cross-process `<pbf>.lock` serialization across downloads/discards/delta apply/reset, single pinned OS `File` handle streaming with OS-level handle+path identity (`PbfFileIdentity`) + SHA-256 base fingerprint verification, strict OsmChange XML validation (un-bypassable 4 MiB event ceiling, O(1) 64-attribute cap, duplicate-attribute rejection, non-retryable cancellation), and canonical `pbf_generation_key` binding across cache, delta checks, and saved builds.
- **Pure `1:19` Studio UI (`studio-ui/src/{App.tsx, utils.ts, data/atlas.ts, styles.css}`)**:
  - Removed `1:1`, `1:5`, `1:10`, `1:50`, `1:100`, and `1:250` scale picker buttons and `Auto Fit` shrinking everywhere in Studio UI — all new selections, presets, countries, continents, home pins, map clicks, custom boxes, and corridor routes default cleanly to ETS2/ATS native **`1:19` (`OneToNineteen`)** scale (while still safely viewing legacy non-`1:19` saved projects with a 1-click `Use 1:19` switch).
- **Permanent Local `.osm.pbf` Memory & Preferences Across Updates (`GET/PUT /api/app/settings`)**:
  - Persists your Local `.osm.pbf` path, remembered extracts list (`Saved Local Extracts` quick-picker chips), preferred data source, download stream count, ETS2/ATS game target, theme, and auto-install preferences atomically in `<workspace_root>/settings.json` with optimistic revision conflict control (`409` retry) and a serialized FIFO client queue.
  - Automatically scans `pbf_cache/*.osm.pbf` on startup (prioritizing `planet-latest.osm.pbf`) so upgrading or reinstalling WorldForge Studio immediately reconnects your downloaded extracts without manual re-browsing, and preserves your chosen Local `.osm.pbf` across map clicks and region changes.

### Verification Summary (v0.17.0)

- **Automated Test Suites (`175/175` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`96/96`** passed, 1 child helper ignored, across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`, including incremental `.osc.gz` create/modify/delete + SHA-256 overlay merge, base-fingerprint mismatch rejection, strict XML/duplicate-attribute/4 MiB comment ceiling/cancellation tests, uncertain-durability generation preservation, allowlisted sidecar cleanup, and persistent `settings.json` + delta HTTP E2E).
  - C# SCS exporter: `dotnet test plugins/exporter-scs/tests -c Release` (**`56/56`** passed).
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`23/23`** passed) + `tsc && vite build`.
- **Live Real-Planet Delta Check, Playwright Studio UI QA, Security & Cross-Family Risk-Gate Verification**:
  - **Live Read-Only Delta Check on Real `89.94 GB` `planet-latest.osm.pbf` & Geofabrik Liechtenstein**: Verified in `4.2s` with zero modification to the base file (`local=#5213, remote=#5219, cadence=day, pending=6 diffs, behind_hours=142, ~570 MB vs 89.94 GB full`, reporting `5 days behind (2026-12-21 → 2026-12-27): missing 6 daily OSM updates covering new/edited roads, junctions, speed limits, buildings & place names`), plus live Geofabrik Liechtenstein (`local=#5011, remote=#5011, pending=0 diffs`).
  - **Live Playwright Studio UI QA**: `0` console errors, `0` page errors, `0` HTTP `>=400` errors, `0` horizontal overflow; visually verified `V0.17.0` badge, pure `1:19` locked scale card (zero legacy scale buttons & zero `Auto Fit` on Planet Earth), auto-detected remembered Local PBF chip persisting across region clicks and reloads (`pbf_streams=32` persisted), and live `Check Diffs` lag/status card.
  - **Security & Cross-Family Risk Gate**: `gitleaks` (`0` leaks across 48 commits & all source trees) and 10-pass independent cross-family risk-gate audit by **`Codex gpt-6.3-astra`** → **`VERDICT: APPROVE`** (`0 P0`, `0 P1`, `0 P2`).

---

## What's New in v0.16.0 ("Planet-Scale Streaming PBF Engine & 1-Click Automated 1:19 Batch Builder Edition" — Zero 2.5M Node Ceiling Crash on 89.94 GB `planet-latest.osm.pbf`, 36 Full-Coverage 1:19 Packs Including Alaska/Hawaii/Greenland & Guided 1-Click Multi-Part Queue)

**89.94 GB Planet Earth `.osm.pbf` support with zero OOM crashes + effortless 1-click full `1:19` batch building**: WorldForge Studio `v0.16.0` eliminates the legacy `2,500,000`-node / `300,000`-way crash when building from full Planet or continental `.osm.pbf` extracts, fixes the squished `Keep 1:19 (Multi-Part)` banner so one click takes you straight into an automated 1:19 batch builder, and expands the curated `1:19` Global Atlas to **36 full-coverage packs** (splitting out dedicated **Alaska**, **Hawaii**, and **Greenland** packs so every single pack covers 100% of its projected bounding box within `<= 4,096` sectors). Upgrades cleanly **in-place** over `v0.15.0` (all saved projects, Atlas registries, and downloaded `.osm.pbf` extracts preserved).

- **Planet-Scale Parallel Streaming `.osm.pbf` Engine (`crates/wf-sources/src/osm.rs`, `rayon`)**:
  - **Strategy 1 — Macro Ways-First Two-Pass Streaming (`>= 50x` covering `>= 35,000 deg²`)**: Scans `Sort.Type_then_ID` PBF section headers with zero decompression, streams global highways/rails/water/landmarks into a RAII disk-spillable `SpillableMacroWayStore` + `BoundedSortedIdSet` (with multi-stage bounded-fan-in external merge `<= 32` open FDs), then resolves only required in-bbox nodes with overlapped 4 MiB buffered I/O + multi-core `rayon` blob decoding and falls back cleanly to unrestricted full-file passes on any section ordering anomaly.
  - **Strategy 2 — Regional Disk-Spilled Streaming (`1:1`–`1:19` Cities, Countries, Continents & Curated Packs)**: Streams arbitrarily large extracts (including **`89.94 GB` `planet-latest.osm.pbf`**) with strictly bounded RAM via `PagedSortedNodeStore` (automatic sorted disk spills + 16 MiB 3-hash `NodeBloomFilter` rejecting out-of-region ways in ~15 ns with zero disk I/O), adaptive per-batch tag-byte subdivision honoring exact caller ceilings, strict cumulative emitted vertex & metadata ceilings, scale-aware per-sector building budgets, lossless unordered-PBF fallbacks (both late-node 2-pass and early-relation `Nodes → Relation → Way` replay), and cooperative cancellation across every I/O, merge, relation, and building-dedup inner loop.
  - **Live 89.94 GB Planet Benchmark Verified**: End-to-end build against a real **`89.94 GB` `planet-latest.osm.pbf`** completed cleanly with zero crashes (`live_osm=true`, `816` roads, `2,736` buildings, `4` tiles).
- **1-Click Automated 1:19 Batch Builder & Clean Stacked Banner (`studio-ui/src/App.tsx`, `GlobalAtlas19Panel.tsx`, `styles.css`, `utils.ts`)**:
  - **Fixed Banner Layout & Instant `Keep 1:19 (Multi-Part)` Routing**: Replaced the cramped narrow warning banner with a clean full-width stacked layout (`span` text above action buttons) where clicking **`Keep 1:19 (Multi-Part)`** immediately switches to the **`1:19 Earth`** tab, smoothly scrolls to and pulses the **1-Click Automated 1:19 Builder**, and pre-selects the exact matching pack(s) for Earth (`36` packs), any continent, country, or custom box.
  - **1-Click Sequential Queue (`Build → Export 1:19 Part → Single Deferred Core Rebuild → Verify → Optional Install + Career`)**: Supports **`Select Unbuilt in View`**, **`All Ready in View`**, **`Clear`**, live per-pack ETA/progress, safe `Cancel Queue` aborting in-flight builds, automatic **`planet-latest.osm.pbf` (`EARTH`) detection** across all 36 packs in `pbf_cache/`, game-scoped ETS2/ATS auto-install isolation, and strict guardrails blocking auto-install when any selected pack fails, is missing its PBF, or Core confirmation fails.
- **36 Full-Coverage 1:19 Curated Packs, Polar/Antimeridian Projection Parity & Seamless v0.15 Migration (`atlas19.rs`, `projection.rs`, `api.rs`, `ModVerifier.cs`)**:
  - Expanded the Global 1:19 Atlas from 33 to **36 curated packs** (adding dedicated **Alaska & Yukon Coast `p0y`**, **Hawaii Islands `p0z`**, and **Greenland & High Arctic `p00`**) so every pack's exact projection-aware full rectangle (`compute_full_rect_sectors_19`) strictly covers 100% of its geographic NE/SW corners (including Southern Hemisphere TM parallel sag, Equatorial TM easting extrema, antimeridian New Zealand `179.9°E`, and polar `±85.051°` constrained builds) within `<= 4,096` sectors.
  - Added full backwards-compatible v0.15 registry migration (`na_canada_east_gl`, historical `na_us_west` Alaska/Hawaii, `as_siberia_far_east`, `af_west`) with durable `legacy_catalog_slug` provenance across repeated implicit and Studio-explicit canonical re-exports, single-catalog status resolution, and HTTP 409 physical-tag collision protection preventing accidental overwrites of unmigrated legacy archives.
  - Scaled `ModVerifier.VerifyAtlasCombo` aggregate ceilings proportionally for multi-GB multi-part combos while preserving strict per-entry and per-archive zip-bomb limits in every extraction pass.

### Verification Summary (v0.16.0)

- **Automated Test Suites (`170/170` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`92/92`** passed, 1 child helper ignored, across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`, including streaming PBF disk-spill / Bloom / multi-stage external merge / unordered `Nodes→Relation→Way` / exact-site cancellation / metadata-amplification tests, polar/equatorial/antimeridian constrained grid parity, and full v0.15 migration + tag-collision E2E tests).
  - C# SCS exporter: `dotnet test plugins/exporter-scs/tests -c Release` (**`56/56`** passed, including multi-part proportional combo scaling & per-entry zip-bomb guard verification).
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`22/22`** passed) + `tsc && vite build`.
- **Live 89.94 GB Planet Benchmark, Playwright Studio UI QA, Security & Cross-Family Risk-Gate Verification**:
  - **Live `89.94 GB` `planet-latest.osm.pbf` Build**: Verified end-to-end streaming extraction on the real 89.94 GB Planet file with zero node-ceiling crashes (`816` roads, `2,736` buildings, `4` tiles, `live_osm=true`).
  - **Live Playwright Studio UI QA**: `0` console errors, `0` page errors, `0` HTTP `>=400` errors, `0` overflow; visually verified the fixed full-width stacked banner (`249px` text inside `294px` banner), instant `Keep 1:19 (Multi-Part)` routing into the glowing 1-Click Automated 1:19 Builder (`36 selected`, cached Planet Earth ready across all 36 packs), once-only 1800ms pulse auto-dismiss, ETS2/ATS preference isolation, and auto-install error/unready guards.
  - **Security & Cross-Family Risk Gate**: `gitleaks` (`0` leaks across git history & all source trees) and 8-pass independent cross-family risk-gate audit by **`Codex gpt-6.3-astra`** → **`VERDICT: APPROVE`** (`0 P0`, `0 P1`, `0 P2`).

---

## What's New in v0.15.0 ("1:19 Global Multi-Part Atlas Edition" — Modular Planet Earth at Full 1:19 Scale with Zero Shrinking & Zero Quality Loss, 33 Curated Packs Across All 6 Continents, Shared `wf_earth19` Core + Real Ocean Ferries, Transactional Multi-Mod Installer & Native ETS2 Combo Validation)

**Full `1:19` scale, zero landmass shrinking, zero quality reduction, and zero paid map DLCs required**: Instead of compressing Planet Earth down to `1:250`, WorldForge Studio `v0.15.0` splits Earth into unlimited independent **Regional Part mods** (`wf_earth19_p<tag>_<slug>_{game}.scs`) that share one unified **`/map/wf_earth19.mbd`** world (`NormalScale = 19`) connected by real, road-attached cross-part ocean ferry ports (`p<tag>_gw`). Upgrades cleanly **in-place** over `v0.14.0` (all saved projects and `.osm.pbf` extracts preserved).

- **1:19 Global Multi-Part World Architecture (`atlas19.rs`, `ScsMapBuilder.cs`, `ModVerifier.cs`)**:
  - **Shared Core + Unlimited Independent Regional Parts**: Emits one lightweight Core archive (`wf_earth19_core_{game}.scs` owning `/map/wf_earth19.mbd`, `def/map_data.sii`, shared custom textures/materials, and bidirectional cross-part ferry links) alongside N completely disjoint Regional Part archives (`wf_earth19_p<tag>_<slug>_{game}.scs` owning shifted sectors, part-namespaced `p<tag>_*` cities, companies, procedural `wfb<tag>*`/`wfg<tag>*` models, and `def/ferry/p<tag>_gw.sui`).
  - **Ocean-Compressed Sector Slots & Zero Collisions**: Automatically packs all **33 curated Full-1:19 Earth Regional Packs** across **Europe (8)**, **Asia (10)**, **Africa (4)**, **North America (6)**, **South America (3)**, and **Oceania (2)** — plus unlimited custom regions (`p10`..`pzz`) — into guaranteed non-overlapping sector slots with rigid vector translation (`TranslateMapRigidly`) preserving exact curved road/mover lengths and rotations across +400 km offsets.
  - **100% Connected Cross-Part Ocean Ferries & 2×1 Highway Transitions**: Every part places a road-connected International Gateway Ferry Port (`p<tag>_gw`) enforcing strict entrance lane compatibility (`IsFerryAccessArmCompatible`) and automatically stepping down 2-lane-only motorway corridors via verified base-game `mod_ger_75` (`2×1` transition T-junction) with **`0` lane mismatches**. Core links all active parts in a bidirectional full mesh (`<= 10` parts) or cyclic global ring + 4 geographically nearest Haversine neighbors (`> 10` parts).
- **Transactional Staging, Cross-Process OS Locks & Static + Native Combo Verification (`api.rs`, `ModVerifier.cs`)**:
  - **8 New `/api/atlas19/*` Endpoints**: `status`, `export-part`, `toggle-part`, `delete-part`, `rebuild-core`, `verify-combo`, `validate-editor`, and `install-ets2` (installing Core + all active Parts and creating/refreshing the standalone `WF_earth19_atlas` career profile).
  - **Full Cross-Process Exclusion & Unified Rollback**: Guards Atlas operations (`Atlas19OsLock`), per-project mutations (`ProjectOsLock` across build/delete/export/editor validation), and live game directories (`DestinationInstallOsLock` across combo install, single-mod install, career profile creation, and editor launch) with OS-level locks (`std::fs::File::try_lock()`), staged archive/Core promotion, and unified whole-combo rollback (`promote_and_commit_atlas19_install_sync`) restoring every pre-existing archive, `profile.sii`, and `profile.bak.sii` byte-identically on any post-promotion error.
  - **Hardened `verify-combo` & `verify-combo-log`**: Enforces unique archive basenames, bounded ZIP extraction, single `manifest.sii` per archive, zero path/sector/UID collisions, placed-in-world-only strong (bidirectional) ferry connectivity across every supplied Part, strict delimiter-terminated package/version matching, and chronological latest-launch session binding (recognizing quoted/unquoted `-edit`/`-preview` targets while ignoring unrelated map launches).
- **Studio UI `1:19 Earth` Workspace (`GlobalAtlas19Panel.tsx`, `App.tsx`, `utils.ts`, `styles.css`)**:
  - Added the dedicated **`1:19 Earth`** navigation tab with active ETS2/ATS combo stats, 1-click **`Verify Combo`**, **`Install + Career`**, **`Validate Combo in ETS2 Editor`**, built-part toggles/deletion, continent filter chips across all **33 curated 1:19 packs**, **`Keep 1:19 (Multi-Part)`** CTA on macro Planet Earth selections, canonical PBF filename parity (`europe.osm.pbf` / `planet.osm.pbf`), delayed status reconciliation across source switches, and pre-build partial-coverage warnings.

### Verification Summary (v0.15.0)

- **Automated Test Suites (`164/164` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`88/88`** passed, 1 child helper ignored, across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`, including real 2-OS-process Atlas/Project/Destination lock contention, 4-case production promote+profile rollback coordinator verification, 11-part canonical Core permutation invariance, and full multi-part HTTP E2E).
  - C# SCS exporter: `dotnet publish` (`win-x64` self-contained single-file, `0` warnings) + `dotnet test plugins/exporter-scs/tests` (**`55/55`** passed, including real-ETS2 multi-part combo verification, serialized `mod_ger_75` 2×1 motorway transition verification, unplaced intermediate ferry port rejection, duplicate archive basename & duplicate manifest rejection, and quoted/unquoted launch-session chronological binding).
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`21/21`** passed) + `tsc && vite build`.
- **Live ETS2 `1.62.4.2s`, Playwright UI QA, Security & Cross-Family Risk-Gate Verification**:
  - **Live ETS2 `1.62.4.2s` Multi-Part Showcase** (live-OSM **Liechtenstein 1:19** `p10` + **Singapore 1:19** `p11` sharing `/map/wf_earth19.mbd`, base game only — zero paid DLCs): `verify-combo` **PASS** (`2` parts, `18` sectors, `0` collisions, `0` errors, `0` lane/look/corner mismatches, `ferry_mode: "real"`, `3` placed in-world ferries, `cross_part_ferry_connected: true`, `6/6` depots reachable), native `-edit wf_earth19` **PASS** (`3/3` archives, **`0` mod errors**), and live `-preview wf_earth19` **PASS** (`spawned=True`, `0%` damage, `3/3` archives, **`0` mod errors**, cabin screenshot visually verified).
  - **Live Playwright Studio UI QA**: `0` console errors, `0` page errors, `0` HTTP `>=400` errors, `0` horizontal overflow (`V0.15.0` badge, `1:19 Earth` tab with `33` curated packs & `2` built parts, `Asia (10)` filter, and `Keep 1:19 (Multi-Part)` CTA visually verified).
  - **Security & Cross-Family Risk Gate**: `gitleaks` (`0` leaks across git history & source trees), `semgrep` (`0` findings across `245` rules), and 6-pass independent cross-family risk-gate audit by **`Codex gpt-6.3-astra`** → **`APPROVE`** (`0 P0`, `0 P1`, `0 P2`).

---

## What's New in v0.14.0 ("Turbo Multi-Stream Resumable Downloader, Live Speed/ETA & 1-Click In-App Auto-Updater Edition" — Up to 100 Parallel HTTP Range Streams, True Pause/Resume Checkpoints, Live Rolling Speed & ETA Telemetry, Clean Activity Log & SHA-256 Verified In-Place Upgrades)

**Zero paid map DLCs required**: Upgrades cleanly **in-place** right over `v0.13.0` (no uninstall needed; all saved projects and downloaded `.osm.pbf` extracts are preserved automatically), and future releases can now be installed with **1 click directly inside WorldForge Studio**.

- **IDM/FDM-Style Multi-Connection Resumable `.osm.pbf` Downloader (`wf-sources` + `wf-server` + `studio-ui`)**:
  - Added a configurable **`Streams`** selector (`Auto | 4 | 8 | 16 | 32 | 64 | 100`) for 1-click `.osm.pbf` downloads (`Auto` dynamically selects **`24` streams** on Amazon S3 / Planet OSM `89.94 GB` snapshots and a polite **`4` streams** on Geofabrik.de mirrors), powered by concurrent HTTP `Range` + `If-Range` workers writing directly to disjoint offsets (`seek_write` / `write_at`).
  - **Adaptive `429`/`503` Backoff & Shared `Retry-After`**: Automatically halves concurrency down to `1` stream on rate limits, keeps surviving workers awake until all in-flight chunks settle (zero stranded chunks), and coordinates global `Retry-After` deadlines across all workers.
  - **Crash-Safe True Pause / Resume & Discard**: Persists chunk bitmaps atomically (`.part` + `.part.state.json`) after `sync_data()` flushes `.part` bytes, recovers orphaned Windows `.bak.*` checkpoints on startup, invalidates stale bitmaps before destructive truncation, holds an `Arc<PbfExtractFileLock>` cross-process filesystem lease across every blocking write, checkpoint, discard, and atomic finalization, enforces strict RFC 9110 strong ETag / 29-byte IMF-fixdate strong-date `Last-Modified` and exact `Content-Range` total validation (preventing mixed-snapshot corruption), isolates single-stream fallback into `.stream.<rand>` temp files so existing segmented progress is never lost, and includes **`Pause & Save`**, **`Resume`**, **`Discard`**, and **`Copy URL (IDM/FDM)`** buttons.
- **Live Speed (`MB/s`), Active Streams & ETA (`~HH:MM`) + Clean Activity Log**:
  - Added a rolling 5-second throughput meter (`ThroughputMeter`) broadcasting live `speed_bps`, `eta_seconds`, `active_streams`, and `downloaded_bytes / total_bytes` per extract (`pbf_download:<key>`) into the Studio progress bar (showing live speed, stream count, remaining time, and estimated completion clock time).
  - Deduplicated WebSocket progress frames in the **Activity Log** so long Planet Earth / country downloads update the live status bar smoothly in place without flooding 100 duplicate log lines.
- **1-Click Verified In-Place App Auto-Updater (`GET /api/app/update-check`, `POST /api/app/update-install`)**:
  - Automatically checks GitHub Releases on launch (and on demand by clicking the **`v0.14.0`** header badge, with singleflight coalescing and 30s success/failure cooldowns) and surfaces an **`Update vX.Y.Z`** pill & popover whenever a newer release is published.
  - Downloads the official Windows x64 NSIS installer over per-hop allowlisted HTTPS (`github.com` / `objects.githubusercontent.com` / `release-assets.githubusercontent.com`), requires an exact `<installer-name>.sha256` sidecar, verifies the installer byte-for-byte inside a reparse-checked directory using exclusive `share_mode(0)` creation followed by `FILE_SHARE_READ`-only on-disk re-hashing held across `Command::spawn()`, and launches the in-place upgrade without uninstalling or touching user data.

### Verification Summary (v0.14.0)

- **Automated Test Suites (`152/152` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`81/81`** passed across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`, including deterministic mock-server regressions for 8-stream downloads, pause/resume, synchronized late-`429` + `Retry-After`, strong vs weak ETag / strict RFC 9110 IMF-fixdate checks, `Content-Range` mismatch, write-failure rollback, cross-process `PbfExtractFileLock` / parent-drop during blocking write & finalization, Windows `FILE_SHARE_READ` write/delete/rename denial, and backup recovery).
  - C# SCS exporter: unchanged since `v0.13.0` (`52/52` verified).
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`19/19`** passed) + `tsc && vite build`.
- **Live End-to-End, Security & Cross-Family Risk-Gate Verification**:
  - Live Playwright Studio UI QA against release `wf-server` (`0` HTTP `>=400`, `0` console errors, `0` page errors, `0` button overflow): verified **`Auto (24x)`** on Planet Earth, **`Auto (4x)`** on Germany, stream chips `Auto / 4 / 8 / 16 / 32 / 64 / 100`, `Copy URL (IDM/FDM)`, and clickable `v0.14.0` update check.
  - Security & independent cross-family review: `gitleaks` (`0` leaks across git history & source trees), `semgrep` (`0` findings across `213` rules), and 5-pass independent cross-family risk-gate audit by **`Codex gpt-6.3-astra`** → **`APPROVE`** (`0 P0`, `0 P1`, `0 P2`).

---

## What's New in v0.13.0 ("Crisp Real Borders, 1-Click Live PBF & Storage Estimates Edition" — Natural Earth 50m + Live Exact OSM Country Borders, Clean Optional Sector Grid Toggle, 1-Click Always-Latest `.osm.pbf` Downloader & Live MB/GB/TB Output Size Telemetry)

**Zero paid map DLCs required**: Every real-border build runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_map.scs` + `base_share.scs` + `base_vehicle.scs` + `def.scs`) and all other supported games (`glTF/GLB`, `BeamNG.drive`, `Minecraft 1.21`, `Farming Simulator 22/25`).

- **Crisp Real Geopolitical Borders (Upgraded `50m` Offline + Live Exact OpenStreetMap Country Hydration)**:
  - Upgraded the bundled offline country dataset from coarse `110m` chords to **`242` Natural Earth `50m` country/territory boundaries** (`worldCountriesData.ts`, `1,613` polygons / `84,877` vertices, retaining full Arctic Canada `83.12°N`, Greenland `83.6°N`, Russia `81.85°N`, Svalbard `80.48°N`, Antarctica `-84.8°S`, and clean Metropolitan France / French Guiana separation).
  - Enabled automatic **live OpenStreetMap administrative border hydration** (`GET /api/atlas/boundary`) for selected countries as well as regions and cities—hugging true coastlines, fjords, islands, and international borders (e.g., Flensburg, Kiel, Fehmarn, Sylt, Bremerhaven) via `refine_boundary_geojson` (`clip_*` overseas-territory filtering, extrema-preserving RDP simplification up to `4,000` vertices, and post-rounding degenerate-ring pruning).
  - Raised backend boundary limits (`MAX_BOUNDARY_POLYS = 4,096`, `MAX_BOUNDARY_VERTS = 250,000`, `8 MiB` `DefaultBodyLimit` on `/api/atlas/plan-sectors` & `/api/projects/{id}/build`) and added a Jordan Curve Theorem center-first `rect_intersects` optimization (3× faster exterior cells) with exact-to-approximate fallback inside a `24M`-op cap so **all 242 bundled 50m countries × 4 scales pass at both `64` and `4,096` Full Coverage (`1,936/1,936` plans)** and full 50m Planet Earth (`977` exact land sectors at `1:250`) plans with `200 OK`.
- **Clean Map Canvas by Default (Optional `Grid` Toolbar Toggle)**:
  - Hid internal 4 km sector grid squares by default in `Borders` and `Draw Box` modes so geopolitical borders stay crisp and uncluttered, while adding an optional **`Grid`** button in the map toolbar (and automatically showing squares in `Sector` click mode).
- **1-Click Always-Latest Local `.osm.pbf` Downloader & Plain-English Guidance (`wf-sources` + `wf-server` + `studio-ui`)**:
  - Added a built-in **75+ extract catalog** (`GET /api/sources/geofabrik/catalog`) covering **Planet Earth**, all **7 continents**, and **65+ countries** using daily `-latest.osm.pbf` URLs from Geofabrik.de and Planet OSM.
  - Added a **1-Click Latest** download button + direct **`Geofabrik.de Extracts ↗`** and **`Planet OSM (Full Earth) ↗`** links inside both the Overpass 64-sector warning banner and the Local PBF guide card (`What is a Local .osm.pbf?`), backed by native async HTTP streaming (`connect_timeout = 20s`, `read_timeout = 30s`, HTTPS redirect enforcement, `128 GiB` safety ceiling, ETag-first HTTP `HEAD` freshness checks so every click stays up to date, `SG`/`MY` canonical archive deduplication, global 2-download concurrency cap, drop-safe `.part` cleanup, live WebSocket progress bar, `>= 10 GB` 2-click confirmation, and instant Cancel).
- **Live Estimated Output Size (`MB` / `GB` / `TB`)**:
  - Upgraded `formatBytes` to `TB`/`PB` and added empirically calibrated `estimateWorldOutputSizes` displaying live **`Est. Mod (<game>)`** and **`Est. Build Cache`** ranges right in the Studio Inspector Telemetry Card (plus high-storage warnings for `>= 15 GB` builds) across ETS2/ATS (`.scs`), glTF (`.glb`), BeamNG (`.zip`), FS25 (`.zip`), and Minecraft (`.zip`, scaling quadratically with `1:1`–`1:8` block scale up to multi-`TB`).
- **Determinism Fix (`exporter-scs`)**:
  - Replaced `rd.Uid % 3` with a deterministic urban candidate counter in `CityGroundDecalBuilder.cs`, eliminating a latent manhole-placement test flake.

### Verification Summary (v0.13.0)

- **Automated Test Suites (`148/148` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`78/78`** passed across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`).
  - C# SCS exporter: `dotnet test plugins/exporter-scs/tests` (**`52/52`** passed) + self-contained `win-x64` single-file release publish.
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`18/18`** passed, including all `242` countries × `4` scales × `{64, 4096}` = `1,936` plans + `50k`-vertex adversarial hole tests) + `tsc && vite build`.
- **Live End-to-End, Security & Review Gates**:
  - Live Playwright Studio UI QA (`0` HTTP `>=400`, `0` console errors, `0` page errors, `0` button overflow): visually verified **Germany** (`92/92` live OSM exact sectors hugging Flensburg/Kiel/Fehmarn with zero square clutter), **Local PBF 1-Click Guide Card**, **Storage Telemetry (`Est. Mod` + `Est. Build Cache`)**, and **Earth — Full Planet** (`977` exact land sectors, clean wrapping).
  - Live ETS2 `1.62.4.2s` native `-edit` validation on live-OSM real-border **Liechtenstein**: **`editor_validated`**, `0` mod errors, `4/4` connected depots, `1,963` procedural buildings.
  - Security & risk-gate review: `gitleaks` (`0` leaks across 42 commits & all source trees), `semgrep` (`0` findings across 245 rules), and 3-pass clean-context adversarial review (`gemini-helium-xhigh` Passes 1–3 → **`APPROVE`**, `0 P0`, `0 P1`).

---

## What's New in v0.12.0 ("True Earth Boundaries & Planet-Scale Edition" — Real Geopolitical Borders, Click-on-Map Country Picker, Full Arctic & Antimeridian Coverage, Land-Only Polygon Sector Tiling, Macro Earth Scales up to 1:250 & Budgets up to 4,096 Sectors)

**Zero paid map DLCs required**: Every real-border clipped country, region, city, continent, or Planet Earth export runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_map.scs` + `base_share.scs` + `base_vehicle.scs` + `def.scs`) and all other supported games (`glTF/GLB`, `BeamNG.drive`, `Minecraft 1.21`, `Farming Simulator 22/25`).

- **Real Country, Continent, Region & City Boundary Polygons (Replacing Rectangular Boxes)**:
  - Bundled **212 Natural Earth sovereign/territory borders** (`worldCountriesData.ts` + `worldBoundaries.ts`) covering every country, microstate (Liechtenstein, Monaco, San Marino, Andorra, Vatican, Singapore, Malta, Luxembourg), and all 7 continents + **Earth — Full Planet**, with instant **Click-on-Map `Borders` picker** (`Borders | Sector | Draw Box`), hover tooltips, and `+` multi-country / multi-region union selections.
  - Added live, cached, singleflight-protected (`tokio::sync::watch`) **OSM Nominatim boundary hydration** (`GET /api/atlas/boundary`, `GET /api/atlas/search`) with strict administrative scope scoring (`classify_nominatim_scope`, rejecting non-administrative parks/buildings/shops from city boundaries) so cities, states, and provinces snap to their true municipal/regional borders.
  - **Land-Only Polygon Sector Tiling & True Polygon Vector Clipping (`api.rs` + `worldBoundaries.ts`)**: Generates ONLY land-intersecting sectors inside the selected geopolitical border (respecting polygon holes and narrow land strips between holes) via shared 64×64 spatial indexing, per-point work-budgeted exact/spiral anchor-windowed planning (`POST /api/atlas/plan-sectors`), and true hole-aware polyline/polygon boundary clipping (trimming roads, rails, rivers, buildings, landcover, and unified area props cleanly at international/municipal borders without spilling into neighboring countries).
- **Full Arctic, Polar & Antimeridian Earth Coverage (Zero 72°N Cutoffs)**:
  - Fixed high-latitude cutoffs across **Northern Canada (`83.23°N`)**, **Greenland (`83.65°N`)**, **Northern Russia (`81.25°N` including Franz Josef Land, Novaya Zemlya, Severnaya Zemlya, New Siberian Islands & Wrangel Island)**, **Svalbard (`80.66°N`)**, and **Antarctica (`-84.8°S`)**, plus full **±180° antimeridian continuity** (Chukotka, Fiji, Bering Strait) using automatic `WebMercatorLocal` projection switching (`|span_lon| > 12° || |origin_lat| > 83°`, scale `1.0` for global spans, `85.051°` clamp), dual-interval antimeridian tile queries, continuous `align_wrapped_vectors_to_tiles` unwrapping across both Overpass and `.osm.pbf`, dateline-splitting segment clipping, and matching inverse Web Mercator region resolution in `plugins/exporter-scs` (`ScsMapBuilder.ApproxLatLonFromWorld`).
- **Planet-Scale Macro Modes (`1:50`, `1:100`, `1:250`) & 4,096-Sector Budgets (100% Earth Coverage)**:
  - Added macro scales (**`1:50 Cont.`**, **`1:100 Hemi`**, **`1:250 Earth`**), `Full (100%)` and custom sector budgets up to **`4,096` sectors**, and **`100% Auto Fit`** so users can build **100% of Germany (`87/87` at `1:19`)**, **Germany + France (`264/264` at `1:19`)**, **Russia (`680/680` at `1:100`)**, **Berlin (`82/82` at `1:1`)**, or **100% of Planet Earth (`912/912` land sectors at `1:250`)** in a single project.
  - Replaced the legacy misleading amber `"Increase budget for wider coverage"` banner with clear, actionable coverage telemetry, one-click auto-fit scale/budget recommendations, explicit server-rejection banners, and accurate unclipped labels for synthetic demo builds.
- **Planet-Scale Resource & Correctness Hardening (`wf-sources`, `wf-exporters`, `wf-ir`, `wf-server`, `exporter-scs`)**:
  - Interruptible `osmpbf::BlobReader` streaming with explicit node/way/vertex/relation ceilings and immediate mid-stream cancellation; `Arc<BuildSlotLease>` held across every blocking build worker; checked pre-allocation dense raster bounds (`MAX_STITCHED_RASTER_SAMPLES = 16,777,216`) in stitched multi-game exporters; canonical variable-width 5–6-digit tile IDs (`parse_tile_id` + C# `TryParseTileOffset` rejecting overpadded/malformed IDs); partial DEM allowance fallback warnings; persisted selection extents/anchors with `boundary_missing` sidecar detection on reopen.

### Verification Summary (v0.12.0)

- **Automated Test Suites (`145/145` passed, `0` warnings)**:
  - Rust workspace: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**`77/77`** passed across `wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-exporters`, `wf-server`, `wf-desktop`, and `e2e_smoke`).
  - C# SCS exporter: `dotnet test plugins/exporter-scs/tests` (**`52/52`** passed) + self-contained `win-x64` single-file release publish.
  - Studio UI frontend: `pnpm --dir studio-ui test` (**`16/16`** passed) + `tsc && vite build`.
- **Live End-to-End & Security Verification**:
  - Live Playwright Studio UI QA (`0` console errors, `0` page errors): visually verified **Germany (`87/87`)**, **Germany + France (`264/264`)**, **Earth — Full Planet (`912/912` exact land sectors with full Arctic Canada, Greenland, Russia & Antarctica)**, **Russia (`680/680`)**, and **Berlin (`82/82` live OSM border)**.
  - Live ETS2 `1.62.4.2s` native `-edit` validation on real-border clipped **Liechtenstein** (`0.12.0-wf.2cce5afea5d8`): **`editor_validated`**, `0` mod errors, `0` lane/look/corner mismatches, `164/164` (`100%`) unified roads, `2/2` connected depots (`has_playable_delivery_route: true`), grounded `0.15m` spawn.
  - Security & independent cross-family risk gate: `gitleaks` (`0` leaks across git history and all 6 source trees) and 4-pass cross-family review (`Codex gpt-6.3-astra` Passes 1–2 + `Claude Opus 5.5` Passes 3–4 → **`APPROVE`**, `0 P0`, `0 P1`).

---

## What's New in v0.11.0 ("Living Metropolis & Iconic World Edition" — Full-Block Urban Paving & Quay Seawalls, Procedural 3D Suspension/Arch Bridges, True 3D Domes & Rooftop LED Billboards, Overhead Highway Gantries & Localized Depot Welcome Signs, One-Click ETS2 Career Profile Setup, Studio 3D Time-of-Day/OSM Inspector/Flythrough & Multi-Game Parity)

**Zero paid map DLCs required**: Every full-block granite city pavement, dark-slate curb, boulevard median planter, OSM landuse ground surface, amber bus bay, vertical granite ashlar waterfront quay seawall, twin-pylon suspension bridge, tied-arch bridge, true 3D dome/onion/vault/skillion roof, glowing rooftop LED billboard, 3D overhead motorway gantry, and localized depot district welcome sign runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_map.scs` + `base_share.scs` + `base_vehicle.scs` + `def.scs`).

- **Seamless Urban Ground & Waterfront Quay Seawalls (`CityGroundDecalBuilder.cs` + `osm.rs`)**:
  - Replaces bare grass gaps around city buildings with full-block urban granite paving (`wf_gnd_city_block`, using exact Liang–Barsky expanded-rectangle road exclusion), dark-slate curb borders, boulevard median planters, real OSM landuse ground surfaces (`beach`, `industrial`, `campus`, `meadow`, `forest` across both Overpass and PBF), real OSM `bus_stop` amber transit bays (`wf_gnd_bus_bay`), cycleway bike chevrons, and vertical 3D granite ashlar waterfront quay seawalls (`wf_seawall`, `Collision = false`).
- **Procedural 3D Iconic Bridges, True 3D Roofs & Rooftop LED Billboards (`ProceduralBuildingGenerator.cs` + `ScsMapBuilder.cs`)**:
  - Builds native binary `.pmd`/`.pmg` **3D twin H-pylon suspension bridges** (parabolic main cables, vertical suspenders, red aviation beacons) and **3D tied-arch bridges** (`wfb*`, `Collision = false`, `8.5m+` headroom, 5-point Hermite spline curvature guard, full `2.7m × 2.7m` tower-leg footprint road clearance, and reversed-road `bridge_structure` metadata propagation).
  - Adds true 3D **`dome`**, **`onion`** (radially outward normals), **`vault`**, and **`skillion`** roof geometry plus glowing Times Square / Shibuya rooftop LED billboards (`wf_billboard_led`) with independent deterministic placement.
- **3D Overhead Motorway Gantries & Localized Depot Welcome Signs (`ProceduralBuildingGenerator.cs` + `ScsMapBuilder.cs`)**:
  - Spans multi-lane highways with non-colliding **3D steel overhead gantry portals** (`wf_gantry_sign`, `7.4m` clear headroom, `MinEdgeClearance >= 0.85m`) and places real base-verified editable district welcome signs (`sign_templ.s_w_citypart`, model `1443`) beside every connected company depot.
- **One-Click Standalone ETS2/ATS Career Profile Setup (`api.rs` + `App.tsx`)**:
  - Added `POST /api/projects/{id}/create-ets2-profile` and the **Create Career Profile** Studio button generating a local Steam-Cloud-OFF profile (`WF_<prefix>_<6-hex-sha256>`) pre-bound to `/map/<id>.mbd` with `<id>_<game>.scs` pre-activated, fail-closed symlink/NTFS-reparse checks across the full Documents hierarchy, ownership marker verification preserving existing careers/saves, atomic staged publication with backup rollback, and a shared destination mutex across profile creation, mod installation, and editor launch.
  - Verified live in ETS2 `1.62.4.2s` main menu (`WF_nyc_v110_223207` auto-selected with `Mods (1 active)` and `0` profile/mod errors).
- **Studio 3D Preview UX Upgrades (`Viewport3D.tsx` + `App.tsx` + `api.rs`)**:
  - Added a continuous **`00:00–24:00` Time-of-Day sun & emissive night window glow slider**, **Click-Any-Building OSM Inspector** (`GET /api/projects/{id}/inspect-point` showing real OSM name, street address, floors, height, roof shape, nearest road, and exact WGS84 coordinates with cancellation-safe bounded blocking workers), **Automated 3D Route Flythrough** (`GET /api/projects/{id}/route-3d`, gliding smoothly at `92m` above the route/arterial spine), and `Seawalls` / `3D Bridges` / `Gantries` telemetry pills.
- **Multi-Game Visual Parity (`wf-export-gltf` + `beamng.rs` + `minecraft.rs` + `fs25.rs`)**:
  - Added strictly convex pitched/domed roofs with true per-face sloped normals (Earcut fallback for concave footprints) and edge-contained `+Y` skyscraper crowns in glTF, 4-sided 3D bridge pylons and double-sided crossbeams in BeamNG, and elevated `min_height_m` building overhangs preserving clear roads/open air underneath with exact `WORLD_SURFACE`/`MOTION_BLOCKING`/`OCEAN_FLOOR` Anvil heightmaps + urban street trees in Minecraft 1.21.

### Live ETS2 `1.62.4.2s` Verification Showcase (v0.11.0, Base Game Only — Zero Paid DLCs)

| Showcase Region | Roads (`Unified`) | Depots | Unique 3D Buildings | Seawalls / 3D Bridges / Gantries | Urban Blocks / Bus Bays | Native `-edit` + Live `-preview` (`mod_errors`) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| **New York Midtown** (US) | `791` (`100%`) | `4/4` | `2,376` | `11` / `2` / `18` | `5,594` / `45` | **PASS** — `editor_validated` (`0` edit / `0` preview; career profile `WF_nyc_v110_223207` live-verified) |
| **Times Sq → Brooklyn Br** (US, 3-tile 10.4 km OSRM Route) | `2,941` (`100%`) | `4/4` | `6,528` | `201` / `16` / `18` | `16,481` / `107` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Singapore Orchard Home** (SG, LHT, Pinned) | `85` (`100%`) | `4/4` | `2,376` | `0` / `0` / `0` | `15,679` / `0` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Tokyo Shibuya** (JP, LHT) | `701` (`100%`) | `4/4` | `2,376` | `35` / `5` / `9` | `7,053` / `0` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Paris Tuileries** (FR) | `880` (`100%`) | `4/4` | `2,176` | `1` / `4` / `6` | `10,261` / `0` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **London Westminster** (UK, LHT) | `811` (`100%`) | `4/4` | `2,176` | `0` / `2` / `18` | `3,646` / `0` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Swiss Alps Gotthard** (CH) | `285` (`100%`) | `2/2` | `387` | `46` / `0` / `0` | `2,762` / `0` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |

> **Honest Certification Note**: All 7 live ETS2 `1.62.4.2s` builds above passed Levels 1–5 (`Archive Integrity`, `Serialized Road & Economy`, `ETS2 Engine Load`, `Native ETS2 Editor Validation`, and `Grounded Vehicle Spawn` with `0` mod errors and visual cabin screenshot inspection), plus automated Studio UI Playwright QA (`0` console/page errors), `133/133` automated tests (`71` Rust + `50` C# + `12` UI), `gitleaks` (`0` leaks), and independent cross-family Codex `gpt-6.3-astra` approval. Levels 6–7 (`Interactive Career Drive & Cargo Delivery` and `Save & Reload`) remain explicitly marked `unverified` in the Validation Ladder until driven interactively in Career Mode (`playable_certified`).

---

## What's New in v0.10.0 ("Photoreal Cityscape Edition" — 1024px DXT5 Specular Architecture, 3D Architectural Relief, Ground-Contact AO, Regional Street Trees & Tropical Palms, Curb-Parked Cars, Granite Sidewalks, Alpine Horizons & Studio 3D Golden Hour + First-Person Street View)

**Zero paid map DLCs required**: Every `1024×1024` DXT5 (`BC3`) specular-masked building texture, 3D awning/balcony/piloti/cornice/crown/water-tower detail, glowing vertical neon blade sign, crimson skyscraper aviation beacon, regional 3D street tree & tropical palm (`base_share.scs`), static curb-parked car (`base_vehicle.scs`), glass bus shelter, waterfront vessel, Alpine mountain horizon ridge, and mid-tone granite sidewalk runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_map.scs` + `base_share.scs` + `base_vehicle.scs` + `def.scs`).

- **AAA 3D Architectural Relief, `1024×1024` DXT5 Albedo+Specular Textures & Ground-Contact AO (`ProceduralBuildingGenerator.cs`)**:
  - Upgraded all 12 regional building packs to mipmapped **`1024×1024` DXT5 (`BC3`)** textures (`1,398,256` bytes) packing per-pixel specular masks in the alpha channel (matte brick/stone vs gleaming reflective glass panes with interior curtains/blinds/shopfronts) rendered via native `eut2.dif.spec.rfx` and Fresnel sky-reflective `eut2.dif.spec.add.env.rfx` (`UseTangents = false` for TruckLib `0.5.4` PMG safety).
  - Baked vertex **Ground-Contact Ambient Occlusion** (`0.56× → 1.0×` over the bottom `3.5m`) so buildings sit crisply grounded on sidewalks instead of looking pasted on.
  - Added block-batched 3D architectural relief with multi-corner Hermite-spline road clearance (`MinEdgeClearance`): **3D structural piloti support columns** under cantilevered `min_height_m >= 2.5m` overhangs, **3D ground-floor striped shopfront awnings**, **3D residential balconies**, **overhanging roof cornices**, **stepped Art Deco / modern skyscraper crowns & spires**, **NYC rooftop wooden water towers & HVAC chillers**, **1024px warm dusk/night glowing windows**, **vertical glowing neon/LED commercial blade signs (`wf_neon_sign`)**, and **crimson skyscraper aviation beacons (`wf_beacon_red`)**.
- **Living Streetscapes: Regional Boulevard Trees, Tropical Palms, Curb-Parked Cars, Modern Street Furniture & Natural Horizons (`AssetCatalog.cs` + `LivingCityBuilder.cs` + `ScsMapBuilder.cs`)**:
  - Registered base-verified `base_share.scs` regional 3D vegetation (`wft*` in `def/world/model.wf_custom.sii`, carrying real loaded `.pmd` `Look`/`Variant` with zero extra archive payload): urban deciduous boulevard trees + iron tree grates (`0601p`), **tropical Date & Washingtonia palms** for equatorial cities (Singapore Orchard Road!), park shade trees, eucalyptus, Mediterranean cypress, and Alpine conifers.
  - Added base-verified static **curb-parked cars & bikes** from `base_vehicle.scs` (`Collision = false`, vehicle-dimension-aware 4-corner clearance tucked cleanly beside curbs completely outside traffic lanes), modern glass bus shelters, benches, cafe umbrella tables, planters, and water-polygon-contained waterfront craft.
  - Replaced flat empty far horizons with base-verified **Alpine mountain ridges (`at_2d001`/`at_2d002`)** in mountainous regions and **perimeter regional tree horizons** in cities.
- **Photorealistic Ground Contrast & Hardened Verification (`CityGroundDecalBuilder.cs` + `ModVerifier.cs`)**:
  - Upgraded sidewalks to rich mid-tone granite flagstones with curb-edge AO, emerald-green cycle lanes, manicured OSM park lawns (`wf_gnd_park_lawn`), pure vector white intersection stop bars + lane arrows, and octagonal cast-iron street manhole covers (`wf_gnd_manhole`).
  - Hardened `AssetCatalog` (`baseReaders` + active `def.scs` `model_def` verification), Hermite-sampled `<= 10m` `RoadSpatialIndex` chords, strict canonical `IsSafeBaseVegetationPmdPath` validation across all `model.wf_custom.sii` entries (rejecting duplicates), unconditional `DDSD_LINEARSIZE` + pixel-format header validation for DXT1/DXT5 `.dds` textures, and surfaced `Trees`, `Parked Cars`, and `3D Streetlife` telemetry pills in Studio UI.
- **Studio 3D Preview Photorealistic Upgrade (`Viewport3D.tsx`)**:
  - Added real-time `PCFSoftShadowMap` directional sun shadows fitted to city bounds, a procedural GLSL **Sky Dome** with sun disc and 3-mode atmosphere cycling (**`Daylight` · `Golden Hour` · `Night`**), enhanced specular water shading, complete GPU texture/shadow/grid disposal, and **First-Person Road-Snapped `Street View` Cab Drive Preview** (spawning on the exact road quad centerline facing down the avenue with `WASD`/Arrows cruise, mouse drag look, `Shift` boost, `Q`/`E` height, and continuous ground-following elevation).

### Live ETS2 `1.62.4.2s` Verification Showcase (v0.10.0, Base Game Only — Zero Paid DLCs)

| Showcase Region | Roads (`Unified`) | Depots | Unique 3D Buildings (`Blocks`) | Street & Park Trees | Parked Cars | Awnings / Neon / Road Marks | Native `-edit` + Live `-preview` (`mod_errors`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| **New York Midtown** (US) | `791` (`100%`) | `4/4` | `2,376` (`211`) | `300` | `64` | `109` / `115` / `122` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Times Sq → Brooklyn Br** (US, 3-tile 10.4 km OSRM Route) | `2,941` (`100%`) | `4/4` | `6,528` (`656`) | `808` | `150` | `1,162` / `303` / `380` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Singapore Orchard Home** (SG, LHT, Pinned) | `85` (`100%`) | `4/4` | `2,376` (`397`) | `165` | `16` | `17` / `1` / `11` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Tokyo Shibuya** (JP, LHT) | `701` (`100%`) | `4/4` | `2,376` (`239`) | `300` | `64` | `590` / `22` / `104` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Paris Tuileries** (FR) | `880` (`100%`) | `4/4` | `2,176` (`331`) | `296` | `64` | `1,280` / `130` / `180` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **London Westminster** (UK, LHT) | `811` (`100%`) | `4/4` | `2,176` (`160`) | `300` | `64` | `525` / `39` / `79` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Swiss Alps Gotthard** (CH) | `285` (`100%`) | `2/2` | `390` (`115`) | `110` | `35` | `2` / `1` / `28` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |

> **Honest Certification Note**: All 7 live ETS2 `1.62.4.2s` builds above passed Levels 1–5 (`Archive Integrity`, `Serialized Road & Economy`, `ETS2 Engine Load`, `Native ETS2 Editor Validation`, and `Grounded Vehicle Spawn` with `0` mod errors and visual cabin screenshot inspection). Levels 6–7 (`Interactive Career Drive & Cargo Delivery` and `Save & Reload`) remain explicitly marked `unverified` in the Validation Ladder until driven interactively in Career Mode (`playable_certified`).

---

## What's New in v0.9.0 ("Google Maps Drive Edition" — 100% Unique Block-Batched 3D Cities, Dusk/Night Glowing Windows, Reflective Glass Skyscrapers, Complete Walk Paths/Crosswalks/Sidewalks, Real Shop Signs, Satellite Map & Point-to-Point Route Drive)

**Zero paid map DLCs required**: Every block-batched `.pmd`/`.pmg` city block, Fresnel sky-reflective glass tower, dusk/night lit-window overlay, continuous curb-to-building concrete sidewalk apron, OSM walk path/cycleway/crosswalk/plaza/parking/sports court decal, real OSM shop/business sign, and living pedestrian/cyclist mover runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_share.scs` + `def.scs`).

- **100% Unique Block-Batched 3D Cities (`ProceduralBuildingGenerator.cs` + `osm.rs` + `buildings.rs`)**:
  - Extrudes ALL real OSM buildings and stepped `building:part` architectural tiers (`min_height_m`, Simple 3D Buildings $O(N)$ spatial outer-shell deduplication, up to `1,800–6,000+` unique buildings per tile — **zero generic Bavarian house fallback**) into `180m × 180m` multi-material binary `.pmd`/`.pmg` city blocks (`wfb*` base-36 token namespace supporting 60M+ models) with exact `.pmd` `ModelBounds` propagated into 5-axis SCS KDOP volumes.
  - Adds **12 HDR-calibrated regional architectural packs**, native ETS2 Fresnel sky-reflective glass skyscrapers (`eut2.dif.spec.add.env.rfx` using base `/material/environment/building_reflection/building_ref.tobj`), and native dusk/night illuminated windows (`eut2.lightmap.night.rfx`, invisible by day and glowing warmly at night with zero extra draw-call explosion).
  - Studio 3D Preview (`wf-export-gltf`) also renders stepped `building:part` tiers from `ground_y + min_height_m` to `ground_y + height_m`.
- **Google Maps Ground Layer & Real Shop/Business Signs (`CityGroundDecalBuilder.cs` + `LivingCityBuilder.cs`)**:
  - Builds non-colliding (`Collision = false`) `250m × 250m` block-batched ground decal meshes (`wfg*`) using native `eut2.dif.decal.over.rfx`: continuous curb-to-building concrete sidewalk aprons + urban road-edge sidewalks (with 4-corner road clearance & `>= 16m` prefab clearance), **100% complete OSM walk paths** (`footway`, `pedestrian`, `cycleway`, `steps` — no 160-segment cap), painted white zebra crosswalks at OSM crossings and signalized urban intersections on exact 3D Hermite road elevation, paved plazas, lined parking lots, and marked sports courts.
  - Dynamically suppresses elevated adjacent road embankment skirts (`RoadTerrain.Size` snapped to `0` or even `>= 10m` with `Road.Recalculate()`) whenever parallel/Y-junction carriageways run alongside each other, enforces ETS2 horizontal minimum road length against `RoadResolution`, hides overlapping secondary `CityArea` GPS labels (`ShowInUi = false`), extracts real OSM `shop_sign` business/place signs (`Bubble Bar`, `St Martin's Lane`), and raises living sidewalk mover density (`up to 48`/tile).
- **Studio UI v0.9.0 ("Google Maps Drive" UX — `MapPicker.tsx` + `App.tsx` + `api.rs`)**:
  - Added **Esri World Imagery `Satellite` basemap** (`Satellite | Fiord | Obsidian | Light | Atlas`) alongside `Spawn Outside My Home` pinning.
  - Added **Point-to-Point Route Drive (`From → To`)**: `POST /api/atlas/route` queries live OSRM driving geometry (with automatic geodesic fallback), renders a glowing teal route corridor on the 2D Atlas, uses exact 2D Supercover Grid DDA (`select_corridor_tiles`) to build ONLY the traversed corridor tiles, persists/restores `route_waypoints` + `max_tiles` in `project.json`, and surfaces `Custom Homes`, `Walk Paths`, `Crosswalks`, `Sidewalks`, and `3D Towers` telemetry pills.

### Live ETS2 `1.62.4.2s` Verification Showcase (v0.9.0, Base Game Only — Zero Paid DLCs)

| Showcase Region | Roads (`Unified`) | Depots | Unique 3D Buildings (`Blocks` / `Stepped Parts`) | Walk Paths / Zebras (`Ground Blocks`) | Signs / Movers | Native `-edit` + Live `-preview` (`mod_errors`) |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| **New York Midtown** (US) | `791` (`100%`) | `4/4` | `2,376` (`210` / `1,966`) | `10,691` / `20` (`221`) | `25` / `37` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Times Sq → Brooklyn Br** (US, 3-tile 10.4 km OSRM Route) | `2,941` (`100%`) | `4/4` | `6,528` (`656` / `4,518`) | `28,276` / `119` (`634`) | `123` / `102` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Singapore Orchard Home** (SG, LHT, Pinned) | `85` (`100%`) | `4/4` | `2,376` (`397` / `594`) | `12,856` / `9` (`253`) | `10` / `52` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Tokyo Shibuya** (JP, LHT) | `701` (`100%`) | `4/4` | `2,376` (`239` / `83`) | `9,804` / `50` (`249`) | `26` / `43` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **London Westminster** (UK, LHT) | `811` (`100%`) | `4/4` | `2,176` (`160` / `1,171`) | `8,928` / `59` (`249`) | `38` / `42` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Berlin Mitte Home** (DE, Pinned) | `449` (`100%`) | `4/4` | `2,176` (`359` / `1,240`) | `8,089` / `42` (`254`) | `29` / `52` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Paris Tuileries** (FR) | `880` (`100%`) | `4/4` | `2,176` (`331` / `373`) | `7,547` / `45` (`236`) | `31` / `32` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **São Paulo Paulista CBD** (BR) | `173` (`100%`) | `4/4` | `2,176` (`296` / `242`) | `13,909` / `14` (`238`) | `10` / `47` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |
| **Swiss Alps Gotthard** (CH) | `285` (`100%`) | `2/2` | `390` (`115` / `0`) | `894` / `8` (`55`) | `28` / `39` | **PASS** — `editor_validated` (`0` edit / `0` preview, screenshot verified) |

> **Honest Certification Note**: All 9 live ETS2 `1.62.4.2s` builds above passed Levels 1–5 (`Archive Integrity`, `Serialized Road & Economy`, `ETS2 Engine Load`, `Native ETS2 Editor Validation`, and `Grounded Vehicle Spawn` with `0` mod errors and visual cabin screenshot inspection). Levels 6–7 (`Interactive Career Drive & Cargo Delivery` and `Save & Reload`) remain explicitly marked `unverified` in the Validation Ladder until driven interactively in Career Mode (`playable_certified`).

---

## What's New in v0.8.0 (Exact Real-World Procedural `.pmg`/`.pmd` Buildings, Spawn Outside My Home, Live Dynamic Street & Highway Signs, Living Pedestrians/Cyclists/Trains/Boats, One-Click ETS2 Editor Validation & Full-Color 3D Preview)

**Zero paid map DLCs required**: Every generated custom binary `.pmd`/`.pmg`/`.mat`/`.tobj`/DXT1 `.dds` building, dynamic editable street/highway/home sign, and living pedestrian/cyclist/train/boat mover runs natively on base ETS2 `1.62.4.2s` (`base.scs` + `base_share.scs` + `def.scs`).

- **Exact Real-World Procedural 3D Buildings (`ProceduralBuildingGenerator.cs` + `ModVerifier.cs`)**:
  - Generates native binary SCS `.pmd`/`.pmg` models, `eut2.dif.spec.rfx` materials, `.tobj` descriptors, and mipmapped `512×512` DXT1 (`BC1`) `.dds` textures directly from real OSM building polygons, heights, roof shapes (`gabled`, `hipped`, `pyramidal`, and concave ear-clipped `flat` + parapet + interior-verified rooftop penthouse), and real OSM `building:colour` / `roof:colour` vertex tinting.
  - Ships **10 HDR-calibrated regional architectural wall packs** (`asian_hdb`, `asian_shop`, `us_glass`, `us_brick`, `eu_classic`, `alpine`, `tropical`, `home_suburb`, `civic_stone`, `industrial`) + **4 roof packs** (`roof_terracotta`, `roof_slate`, `roof_flat`, `roof_copper`), repeating multi-story vertical UV tiling for 30–150m skyscrapers, continuous horizontal UV accumulation for circular towers/rotundas, strict exact polygon-to-circle yard/spawn clearance and `<= 4m` perimeter road clearance, and `def/world/model.wf_custom.sii` registration (`wfb0001`..`wfb9999`).
  - `ModVerifier` deeply verifies every referenced custom `.pmd`/`.pmg`/`.mat`/`.tobj`/`.dds` inside the `.scs` archive with strict path-traversal confinement (`/model/wf_custom/`), `Model.Open` Look/Material/Variant/triangle-index checks, and exact DXT1 DDS header/mipmap byte-length validation.
- **"Spawn Outside My Home" Exact Address Pin & Hermite Spline Grounded Spawns (`App.tsx` + `api.rs` + `ScsMapBuilder.cs`)**:
  - Pin any real-world street address, landmark, or `lat, lon` coordinate in Studio (`Spawn Outside My Home`) — coordinates default to a privacy-safe neutral `"My Home"` label so street-level coordinates are never leaked into exported signs or HaulPack titles.
  - Centers multi-tile slices around the pin, anchors the surface-street backbone (excluding tunnels & bridges), fuses nearby road components pre-hub while reserving starter attachments, and places the truck dead-center in the active driving lane (RHD/LHD) evaluated on the **exact SCS cubic Hermite spline** (shared between `ScsMapBuilder` and `ModVerifier` — `0%` spawn damage across curved avenues!).
  - Clears `28–34m` building/prop/terrain pads around every `Company.SpawnPoints` trailer Load/Unload bay and matches verified `at_0j005` trailer bay lengths to base ETS2 `europe.mbd` so depots have `>= 30m` unobstructed trailer clearance.
- **Real Dynamic Editable Street/Highway Signs, Living Movers & 100% Street-Facing Facades (`osm.rs` + `LivingCityBuilder.cs`)**:
  - Extracts real OSM street names, highway routes, and destinations (`street_sign` / `highway_sign`) with namespaced IDs and renders readable roadside boards via base-verified `sign_templ.s_w_citypart`, `sign_templ.city_start_b`, and `sign_templ.city_start_g` templates (verified live in-game, e.g. `St Martins Lane` in London Westminster!).
  - Populates living base-verified `Mover` pedestrians, strollers, cyclists, trains on OSM rails, and water-polygon-contained boats on wide rivers/harbors (with gap-splitting and `4m` continuous segment clearance so movers never cross highways or dry land).
  - Fixed street-facing building rotation using true building-to-road normal vectors, added Sutherland–Hodgman multi-tile polygon clipping (`clip_polygon_to_box`), and added mega-CBD one-way Fallback 2b bridging (boosting São Paulo Paulista from `87 -> 173` roads and Sydney CBD from `203 -> 314` roads!).
- **One-Click Isolated ETS2 Editor Validation & Studio UI Polish (`api.rs` + `App.tsx` + `tauri.conf.json`)**:
  - Added `POST /api/projects/{id}/validate-ets2-editor` and the one-click **Auto-Validate in ETS2 Editor** button running native `-edit` in an RAII-cleaned `tempfile::TempDir` with checksum-verified staging, concurrency locking, and process cleanup without touching user profiles.
  - Added `blob:` to CSP `connect-src` restoring full-color textured 3D GLB previews with `0` console errors, fixed saved-project build-key matching & home-pin restoration on reopen, hid `.lock` files from Saved Projects cards, and surfaced `Custom Homes`, `Street Signs`, and `Living World` pills in the Validation Ladder.

### Live ETS2 `1.62.4.2s` Verification Showcase (v0.8.0, Base Game Only — Zero Paid DLCs)

| Showcase Region | Roads (`Unified`) | Depots | Buildings (`Custom .pmg`) | Live Street Signs | Living Movers | Home Spawn | Native `-edit` + Live `-preview` (`mod_errors`) |
| --- | ---: | ---: | ---: | ---: | ---: | :---: | --- |
| **Singapore Orchard Home** (SG, LHT) | `85` (`100%`) | `4/4` | `1,800` (`37`) | `3` | `28` | **Pinned** | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **Berlin Mitte Home** (DE) | `449` (`100%`) | `4/4` | `1,800` (`150`) | `13` | `23` | **Pinned** | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **Paris Tuileries** (FR) | `880` (`100%`) | `4/4` | `1,600` (`130`) | `23` | `19` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **London Westminster** (UK, LHT) | `811` (`100%`) | `4/4` | `1,600` (`150`) | `26` | `24` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **São Paulo Paulista CBD** (BR) | `173` (`100%`) | `4/4` | `1,800` (`130`) | `5` | `23` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **Sydney CBD** (AU, LHT) | `314` (`100%`) | `4/4` | `1,600` (`150`) | `22` | `29` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **Swiss Alps Gotthard** (CH) | `285` (`100%`) | `2/2` | `442` (`150`) | `14` | `23` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |
| **New York Midtown** (US) | `791` (`100%`) | `4/4` | `1,800` (`150`) | `19` | `23` | — | **PASS** — `editor_validated` (`0` edit / `0` preview, `0%` dmg, visual shot verified) |

> **Honest Certification Note**: All 8 regions above passed Levels 1–5 (`Archive Integrity`, `Serialized Road & Economy`, `ETS2 Engine Load`, `Native ETS2 Editor Validation`, and `Grounded Vehicle Spawn` with `0` walls, `0` detached prefabs, `0` mod errors, and `>= 30m` clear depot trailer bays). Levels 6–7 (`Interactive Career Drive & Cargo Delivery` and `Save & Reload`) remain explicitly marked `unverified` in the Validation Ladder until driven interactively in Career Mode (`playable_certified`).

## What's New in v0.7.0 (Living Cities, Non-Generic Real-World Neighborhoods, Landmarks, Parks, Playgrounds, Walkways, Tunnels, Seamless 1500m Horizon Floor & CBD Road Connectivity)

**Zero paid map DLCs required**: Every landmark, corner block, 700-model architectural catalog, park, playground, sports pitch, cobblestone plaza, footbridge, walkway underpass, residential hedge/fence, tunnel portal, dirt lane, and 1500m horizon terrain patch is physically verified inside base ETS2 1.62 (`base.scs` + `base_share.scs` + `def.scs`).

- **Non-Generic Real-World Homes & Neighborhood Fidelity (`AssetCatalog.cs` + `ScsMapBuilder.cs` + `osm.rs`)**:
  - Unlocked up to **700 archive-verified base.scs building models** (`maxPerCategory = 160`) spanning 8 distinct architectural subtypes (`house`, `apartment`, `commercial`, `shop`, `hotel`, `civic_school`, `farm`, `industrial`) plus **55 landmarks** and **15 L-shaped corner blocks**, cached in an archive-stamped disk/memory catalog (`scs_buildings_v071_<hash>.json`) that validates every entry and opened DLC archive.
  - Matches real OSM building subtypes (`detached`, `semidetached_house`, `terrace`, `bungalow`, `villa`, `farm`, `shop`, `supermarket`, `hotel`, `school`, `hospital`, `office`, `apartments`, `industrial`), footprint width/depth/height/aspect ratio, and OSM facade/roof colors & materials (`building:colour` + `roof:colour` + `building:material`) directly against PMD `AllLooks` (`709–866` unique `model × look × variant` combos per major metropolis!).
  - Oriented windowed building facades squarely toward the street (`facadeRotFix`), extracted real OSM `place=suburb|quarter|neighbourhood|hamlet` labels for GPS districts, added residential `barrier=hedge/fence/wall` property lines and explicit `service=driveway`/`parking_aisle` driveways (while preserving drivable industrial/alley `highway=service` roads!), painted residential/urban blocks lush green turf beside crisp 3m paved sidewalks, and disabled roadside curb weeds on urban/arterial/highway shoulders.
- **Living City Micro-Details (`LivingCityBuilder.cs`)**:
  - Places real OSM **landmarks** (churches, castles, towers, monuments, stadiums, stations, museums — with per-token deduplication, tower anti-spam, and radius-aware road clearance), **parks & flowering grass** (`terrain_mat.77`), **playgrounds & sports pitches** (`16` verified models), **cobblestone plazas & fountains**, **pedestrian walkways, overhead footbridges & recessed underpasses/walkway tunnels** (`Collision = false`), **parking lots & driveways**, **crosswalk & tunnel signs**, **street furniture POIs** (cafes, bus shelters, kiosks, bike racks), **3D vehicle tunnel portals**, and **unpaved dirt/track lanes** (`ger37`).
  - Verifies every `building_scheme` spline and `sign` token against BOTH active `def/world/*.sii` definitions AND physical `.pmd` archive entries.
- **Seamless 1500m Horizon Floor, Alpine Elevation Safety & Water-Plane Quantization**:
  - Eliminated the "empty far-away floor" beyond 400m by raising ALL terrain/water `BezierPatch.ViewDistance` to `1500m` and adding a seamless `1500m`-wide low-tessellation vegetation-free perimeter horizon skirt collar (`BuildHorizonSkirtPatches`), paired with tiered LOD `ViewDistance` budgets (`1500m` landmarks, `1200m` tall towers, `800m` apartments/corners, `500m` houses, `250–350m` micro-props/splines) for smooth gameplay.
  - Added `NormalizeElevationsForEngine` (mapping high-altitude plateaus and extreme alpine passes like Gotthard Alps into ETS2's safe `[12m, 612m]` envelope while sanitizing non-finite `NaN`/`Infinity` samples — eliminating `<ERROR> suspicious Y pos!`) and `BuildQuantizedMapWaterFeatures` (quantizing water bodies map-wide into `<= 4` consistent per-body planes — strictly below ETS2's 6-plane planar reflection cap, eliminating `<ERROR> Maximum water level count (6) exceeded!`).
- **CBD Road Graph Connectivity & Studio UI Telemetry**:
  - Fixed Origin-arm reversed-subchain topology, opposite-direction seam stitching with Hermite non-degeneracy guards, T-junction early-snap index skipping, and cross-lane 2-lane CBD backbone selection + `mod_ger_8` bridging (boosting **São Paulo** from `8 -> 87` roads and **Sydney** from `13 -> 203` roads!).
  - Surfaced `Landmarks`, `Living City`, and `Portals` validation pills in Studio UI and added static verifier guards for `distinct_water_plane_count <= 6`, `max_item_y <= 680m` (nodes + BezierPatch control points), `non_finite_coord_count == 0`, `empty_spline_scheme_count == 0`, and `unresolved_spline_scheme_count == 0`.

### Live ETS2 `1.62.4.2s` Verification Showcase (v0.7.0, Base Game Only — Zero Paid DLCs)

| Showcase Region | Roads (`Multi`) | Buildings (`Unique Models` / `Look×Var`) | Landmarks / Corners | Parks / Play / Pitch | Walkways (`FB/WT`) / Driveways | Static + Native `-edit` + Live `-preview` |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| **Berlin Mitte–Tiergarten** (DE) | `749` (`42`) | `1,800` (`324` / `709`) | `40` / `47` | `22` / `43` / `16` | `250` (`15/12`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **Paris Centre–Tuileries** (FR) | `915` (`70`) | `1,800` (`291` / `723`) | `40` / `37` | `22` / `27` / `14` | `250` (`10/11`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **London Westminster** (UK, LHT) | `649` (`85`) | `1,800` (`290` / `714`) | `40` / `43` | `24` / `40` / `15` | `250` (`10/14`) / `95` (+`2` portals) | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **São Paulo Paulista CBD** (BR) | `87` (`0`) | `1,500` (`287` / `772`) | `40` / `3` | `24` / `23` / `14` | `250` (`15/10`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **Sydney CBD–Hyde Park** (AU, LHT) | `203` (`0`) | `1,500` (`320` / `752`) | `40` / `8` | `24` / `38` / `12` | `250` (`15/10`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **Gotthard Pass–Göschenen** (CH Alps) | `127` (`0`) | `182` (`65` / `92`) | `7` / `0` | `0` / `1` / `0` | `182` (`10/3`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |
| **New York Central Park–Midtown** (US) | `634` (`85`) | `1,800` (`292` / `866`) | `40` / `79` | `24` / `34` / `16` | `250` (`18/10`) / `95` | **PASS** — `editor_validated`, `0` mod errors (visual shot verified) |

## What's New in v0.6.0 (Zero-DLC Seamless ETS2 1.62 Overhaul, 240+ Diverse Buildings, Physical Borders/Ferry Ports, Anti-Float Terrain & 35-Region Global Verification)

**Zero paid map DLCs required**: Every German rework road & tiled sidewalk, 240+ building model (`4,286` Look×Variant combinations), physical border checkpoint, maritime ferry port, urban streetscape prop, and desert/snow/paved-plaza terrain material is sourced directly from base ETS2 1.62 (`base.scs` + `base_share.scs` + `def.scs`).

- **Seamless Road ↔ Sidewalk ↔ Junction Textures (Zero Seams)**:
  - Switched ETS2 roads to the base-verified German rework family (`ger14` 3+3 motorway, `ger11` 2+2 divided Autobahn, `ger29` 2+2 urban boulevard, `ger1` 1+1 primary, `ger4` 1+1 urban street — all sharing `Look="ger_1"` with `mod_ger_*` intersections) with native `ger_sw_3m_a` 3m tiled sidewalks, `ger_curb_15` granite curbs, `ger_sh_as_15`/`ger_sh_15` shoulders, and `ger_drain_15` drains (`0` road/prefab look mismatches across all 35 global test regions).
  - Fixed native ETS2 Map Editor `Terrain point count doesn't match the saved value!` errors completely (`0` errors across all 35 regions) by matching exact per-corner-model `Terrain.QuadData.Cols` (`GetCornerModelTerrainCols` + `SetPrefabCornerModel`) and using compatible `ger133` corner models on `mod_ger_75` junctions.
- **Anti-Float Conformal Terrain & Paved Urban Plazas**:
  - Added slope-aware adaptive polyline subdivision (`75m` flat, `30m` on steep grades/crests), higher-resolution `BezierPatch` grids (`16`/`24`/`28`), IDW-weighted nearest-road elevation, and 4-pass dual pull-up / push-down bicubic terrain relaxation (`±4.5m` carriageway clearance on final pass).
  - Eliminated trees/weeds bleeding onto paved city blocks: blocked `BezierPatch.Vegetation` on roaded patches, painted urban plazas (`>= 3` buildings) and urban non-highway road embankments with `terrain_mat.151` paved tiles, and added multi-biome terrain painting (arid desert sand for Sahara/Middle East/SW US/Outback, alpine snow above `1,650m`, rock cliffs above `72m` relief).
  - Grounded starter/company/service yards (`TryComputeDryLotPosAlongArm` + yard terrace pads) and building foundations using 5-point center + corner sampling against the conformed `BezierPatch` surface.
- **240+ Diverse Buildings, Per-Tile 85m Anti-Cloning & Streetscape Props**:
  - Unlocked up to **240 base-verified building models** (`60`/category across Germany4/5, Switzerland, Benelux, stable, and base catalogs) with true `.pmg` 3D dimensions and ALL valid `(Look, Variant)` combinations.
  - Added `PickDiverseBuildingModel` with OSM height matching, regional style affinity (`alpine`, `benelux`, `germany`, `mediterranean`, `nordic`, `general`), per-tile **85m spatial anti-cloning** (avoiding nearby repeats whenever alternative models remain in the pool), conservative road-width-aware clearance, tight street-wall alignment parallel to sidewalks (`armRadius + 3m` urban corner zones), and `PlaceUrbanStreetscapeProps` (street trees, bus stops, benches, bins clear of roads and truck spawn).
- **Global Borders, Physical Border Checkpoints & Maritime Ferry Ports**:
  - Expanded `ResolveBorderTerritory` across all 6 inhabited continents plus intercontinental crossings (Istanbul EU↔Asia, Suez Africa↔Asia, Gibraltar EU↔Africa) and major international corridors (DE↔FR, DE↔AT, CH↔LI↔AT, DE↔PL, US↔CA, US↔MX, SG↔MY).
  - Added transactional `PlacePhysicalBorderCheckpoints` to splice bidirectional base-game border checkpoint prefabs (`blkw_2x004`/`de_2x00a`) onto cross-border road chains with ETS2 country transitions (where base `def/country/*.sui` country IDs differ) and welcome/speed signs.
  - Enhanced `PlaceFerryPortsIfMaritime` with compact base ferry terminals (`dlc_no_39`/`ferry_4f001`) triggered by OSM `ferry_terminal` POIs or maritime coastal coverage (`>= 12%` water) and widened `BridgeNearbyRoadComponents` (`220` bridges, `360m` span).
- **Hardened 7-Level Validation Ladder & Per-Export Log Binding (v0.5.0 Audit P0 Fixes)**:
  - Split runtime checks into 7 distinct levels (`1. Archive Integrity`, `2. Serialized Road & Economy`, `3. ETS2 Engine Load`, `4. ETS2 Native Editor Validation`, `5. Grounded Vehicle Spawn`, `6. Drive & Cargo Delivery`, `7. Save & Reload`) with separate Studio UI `Check editor.log.txt` and `Check game.log.txt` actions, launch-session log partitioning, positive career-session requirements, and locked atomic failure-precedence evidence merging (preview logs can never certify or overwrite a failed native editor run).
  - Embedded a unique per-export `PackageVersion` (`0.6.0-wf.<12-hex>`) into `manifest.sii` and `.scs.meta.json` and enforced strict build-ID matching in `ModVerifier.VerifyGameLog` so logs from older exports or mixed sessions can never validate a different `.scs` build.
  - Added static v0.6.0 guardrails for corner terrain Col mismatches, road/prefab look mismatches, midpoint road-to-patch & yard float gaps, border checkpoints, and serialized model / Look×Variant diversity.

## What's New in v0.5.0 (ETS2 1.62 Multi-Region Playability, Road Hierarchy, Sidewalks, Railings, Street Lamps, Signs & EU Borders)

- **ETS2 / ATS Exporter Overhaul (`plugins/exporter-scs`)**:
  - **Real 5-Axis SCS KDOP Bounds & Verified PMD Styles**: Computes world-space 5-axis KDOP bounding volumes (`X`, `Y`, `Z`, `(X+Z)/2`, `(X-Z)/2`) on every serialized `MapItem` (including `Sign` items) plus sector boundaries, and resolves real `.pmd` `Look`/`Variant`/`Material` tokens for every road template and prefab (preventing ETS2 from frustum-culling and physics-culling TruckLib maps into empty sky void).
  - **Full Multi-Lane European Road Hierarchy & Junction Matching**: Automatically classifies OSM roads across `un33_2m` (6-lane divided motorway), `un22_2m` (4-lane divided Autobahn/motorway), `un22` (4-lane urban boulevard), `un11` (2-lane arterial/rural), and `un11_nar` (narrow urban street) with exact per-arm lane matching across `1×1` (`mod_ger_63`/`mod_ger_67`/`mod_ger_65`), `2×1` (`mod_ger_49`/`mod_ger_75`/`mod_ger_50`), and `2×2` (`mod_ger_53`/`mod_ger_88`/`mod_ger_54`) intersections & roundabouts, plus `mod_ger_8` 2-to-1 highway on-ramp tapers bridging divided motorways into 1-lane city networks with `0` lane mismatches and `0` road look-transition mismatches.
  - **Sidewalks, Curbs, Railings, Bridges, Street Lamps & Roadside Signs**: Adds base-game raised tiled urban sidewalks (`un_sw_15` `t00a_00a`) and granite curbs (`un_crb_15` `00a`) using local building-density classification, asphalt/gravel rural shoulders (`un_shasp_15`/`un_sh_15`), centered W-beam outer & double-median crash barriers (`railing.140`) on divided highways and steep mountain grades, seamless asphalt bridges (`un11` + `un_crb_spec` + `railing.13` full concrete bridge parapets/piers on 1-lane bridges; `un22`/`un22_2m` + guardrails on multi-lane bridges), staggered inward-pointing urban street lamps (`mod_ger_7`), rural/highway reflective delineator posts (`219`), urban `ger48` sidewalk junction corners, and roadside 30/50/90 km/h speed signs (`482`/`34`/`93`).
  - **Accurate Piecewise European International Borders**: Replaces coarse bounding boxes with piecewise geographic curves (Rhine river FR↔DE and CH↔LI, Vaals DE↔NL↔BE tri-point + Limburg dip, Vorarlberg LI↔AT, Oder-Neisse DE↔PL, and Slovakia), sets live `IsCountryBorder` / `BackwardCountry` / `ForwardCountry` transitions on universal-road-safe countries (so ETS2 automatically flips country flags, traffic rules, and speed limits on crossing), and places 3D EU Blue Country Welcome + National Speed-Limit Table Signs on both sides of every border crossing.
  - **Grounded, Collision-Clear Truck Spawn (P0)**: Derives `StartPosition` and `StartRotation` directly on a flat, connected, non-bridge drivable road in the Starter Hub component (`+0.15m` above road surface, right-hand lane `+1.75m`, clear of prefab yards, crossings, and roadside buildings) — replacing the legacy `+120m` sky offset.
  - **Working European Traffic Lights & Open-Gate Prefabs (P0)**: Uses base-game German rework crossroads (`mod_ger_63`, `mod_ger_67`, `mod_ger_53`, `mod_ger_88`) with native `cr_1x1` / `cr_2x2` traffic lights (`0` `[prefab]` semaphore errors across Germany, France, Netherlands, Belgium, and Switzerland/Liechtenstein), open-entrance `at_0j005` modern company warehouses (`Node[1]`), open-gap `dlc_it_170` Service stations (`Node[1]`), full-exterior `43001` Starter Garages (`Node[1]`) with multi-arm dry-lot & multi-lane fallback, 1-lane `prefab.59` gas stations, and per-city intro `CameraPoint` items (`["cutscene", city]`).
  - **Zero Floating Roads, Zero Buried Yards, Zero Invisible Walls, Zero Grass Bleed**: Uses `profile160` (`embankment_down`) sloped road shoulders (`4m` tight urban skirts), `75m` DEM-resampled road splines, shared seam-free bicubic `BezierPatch` terrain conformance (`-0.90m` with `DetailVegetation = false` under prefab concrete pads, `-0.85m` / exact bicubic road clearance), real `.pmg` 3D horizontal footprint radius checks (`<= 26m` urban models, `roadDist >= max(19.5m, radius + 10m)`), single unified connected road graph (`100%` of roads in 1 component, `0` road/prefab `Boundary` walls, `0` detached prefabs), at-grade motorway-crossing protection, and calibrated `def/map_data.sii` zoom/player scaling.
  - **Fixed Company & Garage Slave Assignments (P0)**: Configures PPD-created `Prefab.SlaveItems` (`Garage`, `Company`, `Service`, `FuelPump`) in place instead of emitting broken duplicate items, eliminating ETS2's `Company item without company assignment!` and `Garage item without city assignment!` errors and spacing depots `>= 1.1 km` apart for full Quick Job / Freight Market generation.
  - **Maritime-Only Ferries & Valid Unit Names (P1)**: Requires real OSM `amenity=ferry_terminal` POIs before emitting ferry ports (no inland river ferries in Berlin/Liechtenstein) and writes valid `ferry_connection : conn.<src>.<dst>` unit names.
  - **Brand Truck Dealers, 3D Tunnels, Left-Hand Traffic, Expanded 34 EU + 50 US Borders & Owned DLC**:
    - **Brand Truck Dealers**: Places connected ETS2 brand dealers (`dealer20` Volvo / Scania / MAN / Mercedes / DAF / Renault / Iveco) and ATS dealers anchored to the Starter Hub using orthogonal `Node[1]` yaw alignment (`ComputePrefabYawForNode`) and declares `vehicle_brands[]` in city `.sui` definitions.
    - **Full 3D Concrete Tunnels**: Infers OSM `tunnel=yes` / `bridge=yes` even without explicit `layer` tags (`wf-sources`), sets `RoadResolution.Normal` (`15m` step) + `Left.Railings.Models[0]@0` (`railing.37` `small_road_tunnel.pmd` / `railing.28` `city_tunel.pmd`) + `Terrain.Size = 0` so ETS2 renders full illuminated 3D concrete tunnel portals & arches cleanly centered over `un11` roads, and protects tunnel segments from facility junction splitting.
    - **Left-Hand Traffic (LHD) Mode**: Automatically detects LHD regions (UK, Ireland, Japan, Singapore, Australia, New Zealand, India, Southern Africa, while keeping South Korea, Taiwan, and Calais RHD), uses UK `country_id: 10`, UK LHD crossroads (`259`/`24uk`/`19uk`/`22uk`/`217`) across both OSM and synthetic hub/split junctions, left-lane spawns, and left-shoulder roadside signs.
    - **34 European Countries + All 50 US States + DC + Canada/Mexico & ATS Feature Parity**: Expanded piecewise borders across Europe (including English Channel UK/FR, Pyrenees ES/FR, Rhine FR/DE, Adriatic IT/SI/HR, and Baltics/Nordics/Balkans) and North America (Columbia River WA/OR, NM bootheel, Hudson River NY/NJ, Potomac MD/VA, Lake Ontario ON/NY), plus ATS multi-lane road hierarchy (`us_hw_3`/`us_hw_2`/`us_city_2`/`us_pri_2`/`us_urb_1`), lane-count-aware half-widths, ATS junctions, guardrails, bridges, tunnels, lamps, delineators, and US speed signs.
    - **`--dlc-mode owned`, Conformal Terrain Grounding & Multi-Sector Stitching**: Loads owned map DLC archives cleanly, stitches multi-sector (`2×2`+) roads across `4000m` seams up to `18m`, grounds buildings directly onto the exact bicubic `BezierPatch` surface (`SampleExactBezierSurfaceY`, eliminating cliff hovering on steep coasts like Dover), and clears road embankment skirts around prefab concrete yards.
  - **Configurable Prioritized Building Density (P1)**: Replaces the fixed `250`/tile cap with selectable density budgets (`400` / `1,200` / `3,000` / `6,000` or custom `50–10,000`/tile via `--building-budget` and Studio UI) prioritizing landmarks, roadside frontages, and urban centers while showing pre-export retained `%`.
- **Honest 6-Level Validation Ladder, Studio UI Telemetry & Windows Isolated Install Fix (P0)**:
  - Split verification into 6 explicit levels (`1. Archive Integrity`, `2. Serialized Road & Economy` with lane-mismatch, prefab-arm, look-transition, and border-flag checks, `3. ETS2 Engine / Editor Validation` with target-map session isolation, `4. Grounded Vehicle Spawn` checked against serialized road/yard geometry, `5. Drive & Cargo Delivery`, `6. Save & Reload`) via `ModVerifier`, `verify-log`, `GET /api/projects/{id}/validation`, `POST /api/projects/{id}/verify-ets2-log`, and Studio UI Validation Ladder — static checks NEVER claim `playable_certified`.
  - Fixed Windows `resolve_documents_dir()` in `wf-server` to honor `WORLDFORGE_DOCUMENTS_DIR` and overridden `USERPROFILE` during isolated QA/testing instead of unconditionally returning the HKCU Shell Folders Registry path.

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
| **ETS2 / ATS (`.scs`)** | **Beta+ (7/7 v0.7.0 Showcase Cities + 35/35 Global Regions Live-Verified in ETS2 1.62.4.2s)** | Standalone `.mbd` module, zero paid DLCs required (`base.scs`/`base_share.scs`/`def.scs`), BOM-free SII/SUI, 5-axis KDOP bounds, seamless German rework roads & tiled sidewalks (`ger14`/`ger11`/`ger29`/`ger1`/`ger4`/`ger37`, `Look="ger_1"`, `0` look/lane/corner mismatches), **700-model non-generic architectural catalog** (`709–866` Look×Variant combos per city) with OSM subtype/color/material/dimension matching, street-facing facades, **55 landmarks**, **15 corner blocks**, **Living City details** (parks, playgrounds, sports pitches, cobblestone plazas, pedestrian walkways, overhead footbridges, walkway tunnels/underpasses, parking lots, driveways, crosswalks, street furniture, 3D tunnel portals), seamless **1500m horizon terrain collar** + tiered LOD `ViewDistance` budgets, Alpine elevation normalization (`<= 612m`) & map-wide `<= 4` water-plane quantization, physical border checkpoints, maritime ferry ports, Brand Truck Dealers, 3D tunnels, Left-Hand Traffic (LHD) mode, global 6-continent + intercontinental borders, configurable building budgets, and 7-level validation with per-export build-ID log binding. **Live-verified in ETS2 1.62.4.2s (`7/7` v0.7.0 cities + `35/35` v0.6.0 global regions passed native `-edit` & `-preview` with `0` mod errors and visually inspected screenshots).** | **ATS** runtime is not installed on the test host (verified headlessly at Levels 1–2). Career **Levels 6–7** (`drive_and_delivery`, `save_and_reload`) are never auto-claimed from `-edit`/`-preview` runs and require in-game career driving per exported mod. Dense one-way multi-lane CBD tiles (e.g. São Paulo) can still retain a subset of streets when isolated by divided avenues. Outside Europe/North America, base ETS2 European architectural assets are combined with local biomes and OSM color/dimension matching (no native East-Asian or tropical SCS asset packs exist in base ETS2). |
| **glTF / GLB (`.glb`)** | **Beta+** | Single-tile and multi-tile stitched `world.glb`, 6 embedded procedural PBR PNG albedo textures (`terrain`, `water`, `roads`, `rails`, `building_walls`, `building_roofs`) + `TEXCOORD_0` UVs + shared repeating linear+mipmap sampler, 2-primitive textured buildings (walls + roofs), baked vertex normals with verified `+Y` roof/water and outward CW/CCW wall winding, biome/elevation vertex colors, named layer nodes, boundary-exact LOD0/LOD1. | Uses procedural tiled PBR textures rather than satellite orthoimagery. |
| **BeamNG.drive (`.zip`)** | **Beta (Structurally Verified)** | Multi-tile binary `.ter` v9 with exact `squareSize`, 9 self-contained procedural PBR PNG textures packed inside `.zip`, 3-tier `DecalRoad` hierarchy (`road_motorway`, `road_asphalt_2lane`, `road_urban_narrow` on surface roads), 3D Collada bridges (`bridges.dae` with smooth terrain approach ramps & double-sided parapets), UV-mapped 2-material Collada buildings (`buildings.dae` with schema-valid COLLADA 1.4.1 `<asset>` metadata), road-aligned terrain-sampled `SpawnSphere` with `rotationMatrix`, mixed `pine_tree` + `oak_tree` forest, `ScatterSky`, `WaterPlane`. | **Not yet live-verified inside BeamNG.drive** (game not installed on test host); underground tunnels (`z_layer < 0`) are excluded from terrain decals rather than carved through heightmap terrain. |
| **Minecraft Java 1.21 (`.zip`)** | **Beta (Structurally Verified)** | Multi-region Anvil `r.X.Z.mca` (`1`/`2`/`4`/`8` m/block), 24 sections (`-64..319`), 1.21 `level.dat` (DataVersion `3953`, Nether/End stubs, `structure_overrides: []`), 16-block 4-bit palette (asphalt, dashed white centerlines, smooth-stone sidewalks, stone-brick + glowstone streetlamps, ramped elevated bridges with exterior parapets & piers, open-portal underground tunnels with glowstone ceiling lamps, multi-block oak trees with `persistent=true` leaves, hollow buildings with ground doorways & roof parapets), revalidated unobstructed spawn, accurate `MOTION_BLOCKING_NO_LEAVES` & `OCEAN_FLOOR` heightmaps. | **Not yet live-verified inside Minecraft Java client** (client not installed on test host); capped at `4×4` regions (`2048×2048` blocks) per export. |
| **Farming Simulator 25 (`.zip`)** | **Alpha+ (Structurally Verified)** | `modDesc.xml` (`descVersion="95"`, `FSBaseMission`), generated `icon.png`, `1025×1025` DEM, real 3D `<IndexedTriangleSet>` meshes (`wfBuildingsWalls`, `wfBuildingsRoofs`, `wfRoadNetwork`, `wfForestCanopy`) with outward normals and `<Shape static="true">` collisions in `maps/map.i3d`, off-road starter farmyard (`careerStartPoint`, farmhouse, starter John Deere 6M tractor, vehicle shop, grain elevator) with independent terrain sampling, populated `maps/map.xml` hotspots, `placeables.xml`, `vehicles.xml`, and 4-parcel `farmlands.xml`. | **Not yet live-verified inside Farming Simulator 25 / GIANTS Editor** (game not installed on test host); binary `.gdm` crop/foliage density maps remain future work and rectangular worlds still map onto a square DEM grid. |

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
