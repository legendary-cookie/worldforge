import { useEffect, useMemo, useRef, useState } from "react";
import {
  CheckCircle,
  DownloadSimple,
  GlobeHemisphereWest,
  MapPin,
  Play,
  PlusCircle,
  RocketLaunch,
  ShieldCheck,
  SpinnerGap,
  StopCircle,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  Atlas19CatalogItem,
  Atlas19StatusResponse,
  ScaleMode,
  ValidationReport,
} from "../api";
import {
  computeAtlas19BatchSummary,
  formatBytes,
  projectAtlas19PanelView,
  resolveComboBannerTone,
} from "../utils";

const CONTINENT_FILTERS = [
  "All",
  "Europe",
  "Asia",
  "Africa",
  "North America",
  "South America",
  "Oceania",
] as const;

export type Atlas19BatchPhase =
  | "building"
  | "exporting"
  | "rebuilding_core"
  | "installing";

export interface Atlas19BatchState {
  running: boolean;
  phase: Atlas19BatchPhase;
  total: number;
  currentIndex: number;
  currentLabel: string;
  currentTag: string;
  currentStage: string;
  completed: number;
  failed: number;
  stopAfterCurrent: boolean;
}

export interface GlobalAtlas19PanelProps {
  status: Atlas19StatusResponse | null;
  loading: boolean;
  busy: boolean;
  gameTarget: "ets2" | "ats";
  builtProjectId: string | null;
  builtProjectName: string;
  builtProjectScale: ScaleMode | null;
  hasFreshBuild: boolean;
  downloadingPbfKey: string | null;
  planetPbfCached: boolean;
  comboValidation: ValidationReport | null;
  comboMessage: string | null;
  comboOutcome: "ok" | "error" | null;
  continentFilter: string;
  selectedSlugs: string[];
  autoInstallAfterBatch: boolean;
  pulseNonce: number;
  lastConsumedPulseNonce: number;
  batchState?: Atlas19BatchState | null;
  onChangeContinentFilter: (continent: string) => void;
  onChangeSelectedSlugs: (slugs: string[]) => void;
  onChangeAutoInstall: (enabled: boolean) => void;
  onConsumePulseNonce: (nonce: number) => void;
  onRefresh: () => void;
  onAddCurrentProject: (catalogSlug?: string | null, displayTitle?: string | null) => void;
  onFocusCatalogRegion: (region: Atlas19CatalogItem) => void;
  onBuildSingleRegion: (region: Atlas19CatalogItem) => void;
  onRunBatch: (regions: Atlas19CatalogItem[], autoInstall: boolean) => void;
  onStopBatchAfterCurrent: () => void;
  onCancelBatchNow: () => void;
  onRebuildCore: () => void;
  onDownloadRegionPbf: (pbfKey: string) => void;
  onTogglePart: (partTag: string, enabled: boolean) => void;
  onRemovePart: (partTag: string) => void;
  onVerifyCombo: () => void;
  onInstallCombo: () => void;
  onValidateEditor: () => void;
}

export default function GlobalAtlas19Panel({
  status,
  loading,
  busy,
  gameTarget,
  builtProjectId,
  builtProjectName,
  builtProjectScale,
  hasFreshBuild,
  downloadingPbfKey,
  planetPbfCached,
  comboValidation,
  comboMessage,
  comboOutcome,
  continentFilter,
  selectedSlugs,
  autoInstallAfterBatch,
  pulseNonce,
  lastConsumedPulseNonce,
  batchState,
  onChangeContinentFilter,
  onChangeSelectedSlugs,
  onChangeAutoInstall,
  onConsumePulseNonce,
  onRefresh,
  onAddCurrentProject,
  onFocusCatalogRegion,
  onBuildSingleRegion,
  onRunBatch,
  onStopBatchAfterCurrent,
  onCancelBatchNow,
  onRebuildCore,
  onDownloadRegionPbf,
  onTogglePart,
  onRemovePart,
  onVerifyCombo,
  onInstallCombo,
  onValidateEditor,
}: GlobalAtlas19PanelProps) {
  const [confirmRemoveKey, setConfirmRemoveKey] = useState<string | null>(null);
  const [pulseActive, setPulseActive] = useState<boolean>(false);
  const batchCardRef = useRef<HTMLDivElement | null>(null);

  // P2-05 & NEW-P2-01: Scope summary, parts, AND catalog built/enabled pills strictly to `gameTarget`!
  const { statusMatchesGame, summary, parts, catalog, hasActiveParts } = useMemo(
    () => projectAtlas19PanelView(status, gameTarget),
    [status, gameTarget]
  );

  // P2-04: Parent owns `lastConsumedPulseNonce` so unmounting/remounting this panel on tab switch
  // NEVER replays the previous pulse animation or scroll; separate timer effect ensures updating
  // `lastConsumedPulseNonce` does not cancel the 1800ms auto-dismiss timeout.
  useEffect(() => {
    if (!pulseNonce || pulseNonce <= lastConsumedPulseNonce) return;
    onConsumePulseNonce(pulseNonce);
    setPulseActive(true);
    batchCardRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }, [pulseNonce, lastConsumedPulseNonce, onConsumePulseNonce]);

  useEffect(() => {
    if (!pulseActive) return;
    const timer = setTimeout(() => setPulseActive(false), 1800);
    return () => clearTimeout(timer);
  }, [pulseActive]);

  const filteredCatalog = useMemo(() => {
    if (continentFilter === "All") return catalog;
    return catalog.filter((c) => c.continent === continentFilter);
  }, [catalog, continentFilter]);

  const continentCounts = useMemo(() => {
    const map: Record<string, number> = { All: catalog.length };
    for (const c of catalog) {
      map[c.continent] = (map[c.continent] ?? 0) + 1;
    }
    return map;
  }, [catalog]);

  const selectedSet = useMemo(() => new Set(selectedSlugs), [selectedSlugs]);
  const batchSummary = useMemo(
    () => computeAtlas19BatchSummary(catalog, selectedSlugs),
    [catalog, selectedSlugs]
  );

  const toggleRegionSelection = (slug: string) => {
    onChangeSelectedSlugs(
      selectedSlugs.includes(slug)
        ? selectedSlugs.filter((s) => s !== slug)
        : [...selectedSlugs, slug]
    );
  };

  const selectUnbuiltInView = () => {
    onChangeSelectedSlugs(filteredCatalog.filter((c) => !c.built).map((c) => c.slug));
  };

  const selectAllInView = () => {
    onChangeSelectedSlugs(filteredCatalog.map((c) => c.slug));
  };

  const selectedRegions = useMemo(
    () => catalog.filter((c) => selectedSet.has(c.slug)),
    [catalog, selectedSet]
  );

  const canAddBuilt =
    statusMatchesGame &&
    Boolean(builtProjectId) &&
    hasFreshBuild &&
    builtProjectScale === "OneToNineteen";
  const comboBannerTone = resolveComboBannerTone(comboOutcome, comboValidation);
  const isBatchRunning = Boolean(batchState?.running);

  return (
    <div className="atlas19-panel">
      <div className="atlas19-hero">
        <div className="atlas19-hero-head">
          <span className="atlas19-hero-title">
            <GlobeHemisphereWest size={15} weight="fill" />
            1:19 Full-Quality Global Atlas
          </span>
          <span className="scale-badge">1:19 · Full Quality</span>
        </div>
        <p className="atlas19-hero-sub">
          Split Earth into modular <code className="mono">wf_earth19</code> part mods with{" "}
          <strong>zero shrinking</strong> and <strong>zero quality loss</strong>. Pick any packs
          below and build them automatically in one click.
        </p>
      </div>

      {/* 1-Click Automated 1:19 Batch Builder (v0.16.0) */}
      <div
        ref={batchCardRef}
        className={`atlas19-batch-card ${pulseActive ? "pulse-highlight" : ""}`}
      >
        <div className="atlas19-batch-head">
          <span className="atlas19-section-label">1-Click Automated 1:19 Builder</span>
          <span className="atlas19-status-pill ok">
            {selectedSlugs.length} selected
          </span>
        </div>

        <div className={`atlas19-batch-source ${planetPbfCached ? "ok" : ""}`}>
          {planetPbfCached ? (
            <>
              <CheckCircle size={13} weight="fill" />
              <span>Using cached Planet Earth .osm.pbf — all {catalog.length} packs ready</span>
            </>
          ) : batchSummary.count > 0 && batchSummary.readyCount === batchSummary.count ? (
            <>
              <CheckCircle size={13} weight="fill" />
              <span>Local .osm.pbf extracts ready for all {batchSummary.count} selected packs</span>
            </>
          ) : (
            <>
              <DownloadSimple size={13} />
              <span>
                Select packs below or download{" "}
                <button
                  type="button"
                  className="banner-action"
                  disabled={busy || downloadingPbfKey === "EARTH"}
                  onClick={() => onDownloadRegionPbf("EARTH")}
                  style={{ display: "inline", padding: "1px 6px", marginLeft: 4 }}
                >
                  {downloadingPbfKey === "EARTH" ? "Downloading..." : "Planet Earth PBF"}
                </button>
              </span>
            </>
          )}
        </div>

        {isBatchRunning && batchState ? (
          <div className="atlas19-batch-progress">
            <div className="atlas19-part-name">
              <SpinnerGap size={12} className="spin" style={{ marginRight: 5 }} />
              Part {batchState.currentIndex + 1} / {batchState.total}:{" "}
              <code className="mono atlas19-tag">p{batchState.currentTag}</code>{" "}
              {batchState.currentLabel}
            </div>
            <div className="atlas19-batch-bar">
              <div
                className="atlas19-batch-bar-fill"
                style={{
                  width: `${Math.round(
                    ((batchState.completed + batchState.failed) / Math.max(1, batchState.total)) *
                      100
                  )}%`,
                }}
              />
            </div>
            <div className="atlas19-batch-meta mono">
              {batchState.currentStage} · {batchState.completed} done
              {batchState.failed > 0 ? ` · ${batchState.failed} failed` : ""}
              {batchState.stopAfterCurrent ? " · Stopping after current part..." : ""}
            </div>
            <div className="atlas19-combo-actions">
              <button
                type="button"
                className="btn secondary compact"
                disabled={
                  batchState.stopAfterCurrent ||
                  batchState.phase === "rebuilding_core" ||
                  batchState.phase === "installing"
                }
                onClick={onStopBatchAfterCurrent}
              >
                <StopCircle size={13} />
                {batchState.stopAfterCurrent ? "Stopping..." : "Stop After Part"}
              </button>
              <button
                type="button"
                className="btn danger compact"
                disabled={batchState.phase !== "building"}
                title={
                  batchState.phase === "building"
                    ? "Cancel the active PBF build immediately and stop the batch"
                    : "Atomic export/Core/install step must finish safely before stopping"
                }
                onClick={onCancelBatchNow}
              >
                {batchState.phase === "building" ? "Cancel Now" : "Finishing Step..."}
              </button>
            </div>
          </div>
        ) : (
          <>
            <div className="atlas19-batch-tools">
              <button
                type="button"
                className="stream-chip"
                disabled={busy || filteredCatalog.length === 0}
                onClick={selectUnbuiltInView}
              >
                Unbuilt in View ({filteredCatalog.filter((c) => !c.built).length})
              </button>
              <button
                type="button"
                className="stream-chip"
                disabled={busy || filteredCatalog.length === 0}
                onClick={selectAllInView}
              >
                All in View ({filteredCatalog.length})
              </button>
              {selectedSlugs.length > 0 && (
                <button
                  type="button"
                  className="stream-chip"
                  disabled={busy}
                  onClick={() => onChangeSelectedSlugs([])}
                >
                  Clear
                </button>
              )}
            </div>

            {batchSummary.count > 0 && (
              <div className="atlas19-batch-meta mono">
                ~{batchSummary.totalSectors.toLocaleString()} sectors · ~
                {formatBytes(batchSummary.totalArchiveBytes)} ·{" "}
                {batchSummary.readyCount}/{batchSummary.count} PBF ready
                {batchSummary.missingPbfKeys.length > 0
                  ? ` (needs: ${batchSummary.missingPbfKeys.join(", ")})`
                  : ""}
              </div>
            )}

            <label className="atlas19-batch-opt">
              <input
                type="checkbox"
                checked={autoInstallAfterBatch}
                disabled={busy}
                onChange={(e) => onChangeAutoInstall(e.target.checked)}
              />
              <span>Auto-install to {gameTarget.toUpperCase()} + Career Profile when all selected parts succeed</span>
            </label>

            <button
              type="button"
              className="btn compact"
              style={{ width: "100%" }}
              disabled={busy || batchSummary.count === 0 || batchSummary.readyCount === 0}
              onClick={() => onRunBatch(selectedRegions, autoInstallAfterBatch)}
              title="Automatically build each selected 1:19 region from local PBF, export into wf_earth19, and rebuild shared Core"
            >
              {busy ? <SpinnerGap size={13} className="spin" /> : <Play size={13} weight="fill" />}
              {batchSummary.count === 0
                ? "Check Regions Below to Batch Build (1:19)"
                : `Build & Export ${batchSummary.readyCount} Selected 1:19 Part${
                    batchSummary.readyCount === 1 ? "" : "s"
                  }`}
            </button>
          </>
        )}
      </div>

      {/* Active Multi-Part Combo Summary */}
      <div className="atlas19-summary-card">
        <div className="atlas19-summary-head">
          <span className="atlas19-section-label">
            Active {gameTarget.toUpperCase()} Combo (<code className="mono">/map/wf_earth19.mbd</code>)
          </span>
          <button
            type="button"
            className="banner-action"
            disabled={loading || busy}
            onClick={onRefresh}
          >
            {loading ? "Loading..." : "Refresh"}
          </button>
        </div>

        <div className="atlas19-stats-grid mono">
          <div className="atlas19-stat">
            <span className="atlas19-stat-k">Parts</span>
            <span className="atlas19-stat-v">
              {summary?.active_part_count ?? 0}/{summary?.built_part_count ?? 0}
            </span>
          </div>
          <div className="atlas19-stat">
            <span className="atlas19-stat-k">1:19 Sectors</span>
            <span className="atlas19-stat-v">
              {(summary?.total_emitted_sectors ?? 0).toLocaleString()}
            </span>
          </div>
          <div className="atlas19-stat">
            <span className="atlas19-stat-k">Ferries</span>
            <span className="atlas19-stat-v">{summary?.ferry_connection_count ?? 0}</span>
          </div>
          <div className="atlas19-stat">
            <span className="atlas19-stat-k">Size</span>
            <span className="atlas19-stat-v">
              {formatBytes(summary?.total_archive_bytes ?? 0)}
            </span>
          </div>
        </div>

        {hasActiveParts && (!summary?.core_ready || summary?.core_needs_rebuild) && (
          <div className="banner warn banner-stack" style={{ marginTop: 6 }}>
            <div className="banner-top-row">
              <WarningCircle size={14} weight="fill" />
              <span>
                Shared <code className="mono">wf_earth19</code> Core needs rebuild (deferred or interrupted batch). Rebuild Core to enable Verify &amp; Install.
              </span>
            </div>
            <div className="banner-actions-row">
              <button
                type="button"
                className="banner-action primary"
                disabled={busy}
                onClick={onRebuildCore}
              >
                Rebuild Shared Core
              </button>
            </div>
          </div>
        )}

        {summary?.ram_advisory && (
          <div className="banner warn" style={{ marginTop: 6 }}>
            <WarningCircle size={14} weight="fill" />
            <span>{summary.ram_advisory}</span>
          </div>
        )}

        <div className="atlas19-combo-actions">
          <button
            type="button"
            className="btn secondary compact"
            disabled={busy || !hasActiveParts}
            onClick={onVerifyCombo}
            title="Verify 0 archive path, sector, or UID collisions across Core + all active parts"
          >
            <ShieldCheck size={13} weight="bold" />
            Verify Combo
          </button>
          <button
            type="button"
            className="btn compact"
            disabled={busy || !hasActiveParts}
            onClick={onInstallCombo}
            title="Install Core + all active parts to mod/ and create/update WF_earth19_atlas career profile"
          >
            <RocketLaunch size={13} weight="bold" />
            Install + Career
          </button>
        </div>
        <button
          type="button"
          className="btn secondary compact"
          style={{ width: "100%" }}
          disabled={busy || !hasActiveParts}
          onClick={onValidateEditor}
          title="Run isolated native ETS2/ATS Map Editor (-edit wf_earth19) mounting Core + all active parts"
        >
          <ShieldCheck size={13} />
          Validate Combo in {gameTarget.toUpperCase()} Editor
        </button>

        {comboMessage && (
          <div className={`banner ${comboBannerTone}`} style={{ marginTop: 6 }}>
            {comboBannerTone === "warn" ? (
              <WarningCircle size={14} weight="fill" />
            ) : (
              <CheckCircle size={14} weight="fill" />
            )}
            <span>{comboMessage}</span>
          </div>
        )}
      </div>

      {/* Add currently built custom 1:19 project */}
      {canAddBuilt && (
        <div className="atlas19-add-current">
          <button
            type="button"
            className="btn compact"
            style={{ width: "100%" }}
            disabled={busy}
            onClick={() => onAddCurrentProject(null, builtProjectName)}
          >
            {busy ? (
              <SpinnerGap size={13} className="spin" />
            ) : (
              <PlusCircle size={14} weight="bold" />
            )}
            Add &ldquo;{builtProjectName}&rdquo; (1:19) to Global Atlas
          </button>
        </div>
      )}

      {/* Installed / Built Parts */}
      {parts.length > 0 && (
        <div className="atlas19-section">
          <div className="atlas19-section-label">
            Built Parts ({parts.length}) · Toggle Active Regions
          </div>
          <div className="atlas19-parts-list">
            {parts.map((part) => (
              <div
                key={`${part.game_target}_${part.part_tag}`}
                className={`atlas19-part-row ${part.enabled ? "active" : "paused"}`}
              >
                <label className="atlas19-part-toggle">
                  <input
                    type="checkbox"
                    checked={part.enabled}
                    disabled={busy || !statusMatchesGame}
                    onChange={(e) => onTogglePart(part.part_tag, e.target.checked)}
                  />
                  <div className="atlas19-part-info">
                    <span className="atlas19-part-name">
                      <code className="mono atlas19-tag">p{part.part_tag}</code> {part.label}
                    </span>
                    <span className="atlas19-part-meta mono">
                      {part.emitted_sectors.length} sec · {formatBytes(part.archive_bytes)} · port{" "}
                      {part.gateway_ferry_token || "n/a"} · ({part.sector_offset_x >= 0 ? "+" : ""}
                      {part.sector_offset_x},{part.sector_offset_z >= 0 ? "+" : ""}
                      {part.sector_offset_z})
                    </span>
                  </div>
                </label>
                {confirmRemoveKey === `${gameTarget}:${part.part_tag}` ? (
                  <div className="atlas19-inline-actions">
                    <button
                      type="button"
                      className="btn danger compact"
                      disabled={busy || !statusMatchesGame}
                      onClick={() => {
                        setConfirmRemoveKey(null);
                        onRemovePart(part.part_tag);
                      }}
                    >
                      Remove
                    </button>
                    <button
                      type="button"
                      className="btn secondary compact"
                      onClick={() => setConfirmRemoveKey(null)}
                    >
                      No
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="icon-btn"
                    disabled={busy || !statusMatchesGame}
                    title={`Remove part p${part.part_tag} from 1:19 Global Atlas`}
                    aria-label={`Remove part p${part.part_tag}`}
                    onClick={() => setConfirmRemoveKey(`${gameTarget}:${part.part_tag}`)}
                  >
                    <Trash size={13} />
                  </button>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Curated Full-1:19 Earth Regional Packs */}
      <div className="atlas19-section">
        <div className="atlas19-section-label">
          {catalog.length} Full-1:19 Earth Regional Packs (All 6 Continents)
        </div>
        <div
          className="atlas19-continent-chips"
          role="tablist"
          aria-label="Filter 1:19 regions by continent"
        >
          {CONTINENT_FILTERS.map((cont) => (
            <button
              key={cont}
              type="button"
              role="tab"
              aria-selected={continentFilter === cont}
              className={`stream-chip ${continentFilter === cont ? "active" : ""}`}
              onClick={() => onChangeContinentFilter(cont)}
            >
              {cont === "North America"
                ? "N. America"
                : cont === "South America"
                  ? "S. America"
                  : cont}{" "}
              ({continentCounts[cont] ?? 0})
            </button>
          ))}
        </div>

        <div className="atlas19-catalog-list">
          {filteredCatalog.map((reg) => {
            const isDl = downloadingPbfKey === reg.pbf_key;
            const isChecked = selectedSet.has(reg.slug);
            return (
              <div
                key={reg.slug}
                className={`atlas19-region-card ${reg.built ? "built" : ""} ${
                  isChecked ? "selected" : ""
                }`}
              >
                <div className="atlas19-region-top">
                  <label className="atlas19-region-check">
                    <input
                      type="checkbox"
                      checked={isChecked}
                      disabled={busy}
                      onChange={() => toggleRegionSelection(reg.slug)}
                    />
                    <span className="atlas19-region-name">
                      <code className="mono atlas19-tag">p{reg.part_tag}</code> {reg.name}
                    </span>
                  </label>
                  <span
                    className={`atlas19-status-pill ${
                      reg.built ? (reg.enabled ? "ok" : "paused") : "idle"
                    }`}
                  >
                    {reg.built ? (reg.enabled ? "Active" : "Paused") : `${reg.est_sectors_19} sec`}
                  </span>
                </div>
                <div className="atlas19-region-meta mono">
                  <span>{reg.continent}</span>
                  <span>·</span>
                  <span>~{formatBytes(reg.est_archive_mb * 1024 * 1024)}</span>
                  <span>·</span>
                  <span>PBF: {reg.pbf_source_key ?? reg.pbf_key}</span>
                  {reg.pbf_cached && (
                    <span className="atlas19-cached-dot">
                      {reg.pbf_source_key === "EARTH" ? "cached · Planet" : "cached"}
                    </span>
                  )}
                </div>
                <div className="atlas19-region-actions">
                  {reg.pbf_cached ? (
                    <button
                      type="button"
                      className="btn compact"
                      disabled={busy}
                      onClick={() => onBuildSingleRegion(reg)}
                      title={`Build ${reg.name} at full 1:19 scale and export directly into wf_earth19 in one click`}
                    >
                      <Play size={11} weight="fill" />
                      {reg.built ? "Rebuild 1:19" : "Build 1:19"}
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn secondary compact"
                      disabled={busy}
                      onClick={() => onDownloadRegionPbf(reg.pbf_key)}
                      title={`Download latest ${reg.pbf_key} .osm.pbf extract`}
                    >
                      {isDl ? (
                        <SpinnerGap size={12} className="spin" />
                      ) : (
                        <DownloadSimple size={12} />
                      )}
                      {isDl ? "Downloading..." : `Get ${reg.pbf_key} PBF`}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn secondary compact"
                    disabled={busy}
                    onClick={() => onFocusCatalogRegion(reg)}
                    title={`Inspect ${reg.name} on the 2D map`}
                  >
                    <MapPin size={12} />
                    Map
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
