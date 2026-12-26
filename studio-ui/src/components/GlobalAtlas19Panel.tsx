import { useMemo, useState } from "react";
import {
  CheckCircle,
  DownloadSimple,
  GlobeHemisphereWest,
  MapPin,
  PlusCircle,
  RocketLaunch,
  ShieldCheck,
  SpinnerGap,
  Trash,
  WarningCircle,
} from "@phosphor-icons/react";
import type {
  Atlas19CatalogItem,
  Atlas19StatusResponse,
  ScaleMode,
  ValidationReport,
} from "../api";
import { formatBytes, projectAtlas19PanelView, resolveComboBannerTone } from "../utils";

const CONTINENT_FILTERS = [
  "All",
  "Europe",
  "Asia",
  "Africa",
  "North America",
  "South America",
  "Oceania",
] as const;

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
  comboValidation: ValidationReport | null;
  comboMessage: string | null;
  comboOutcome: "ok" | "error" | null;
  onRefresh: () => void;
  onAddCurrentProject: (catalogSlug?: string | null, displayTitle?: string | null) => void;
  onFocusCatalogRegion: (region: Atlas19CatalogItem) => void;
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
  comboValidation,
  comboMessage,
  comboOutcome,
  onRefresh,
  onAddCurrentProject,
  onFocusCatalogRegion,
  onDownloadRegionPbf,
  onTogglePart,
  onRemovePart,
  onVerifyCombo,
  onInstallCombo,
  onValidateEditor,
}: GlobalAtlas19PanelProps) {
  const [continentFilter, setContinentFilter] = useState<string>("All");
  const [confirmRemoveKey, setConfirmRemoveKey] = useState<string | null>(null);

  // P2-05 & NEW-P2-01: Scope summary, parts, AND catalog built/enabled pills strictly to `gameTarget`!
  const { statusMatchesGame, summary, parts, catalog, hasActiveParts } = useMemo(
    () => projectAtlas19PanelView(status, gameTarget),
    [status, gameTarget]
  );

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

  const canAddBuilt =
    statusMatchesGame &&
    Boolean(builtProjectId) &&
    hasFreshBuild &&
    builtProjectScale === "OneToNineteen";
  const comboBannerTone = resolveComboBannerTone(comboOutcome, comboValidation);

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
          <strong>zero shrinking</strong> and <strong>zero quality loss</strong>. One shared Core
          connects every installed region via real ocean ferries.
        </p>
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

      {/* Add currently built 1:19 project */}
      <div className="atlas19-add-current">
        {canAddBuilt ? (
          <button
            type="button"
            className="btn compact"
            style={{ width: "100%" }}
            disabled={busy}
            onClick={() => onAddCurrentProject(null, builtProjectName)}
          >
            {busy ? <SpinnerGap size={13} className="spin" /> : <PlusCircle size={14} weight="bold" />}
            Add &ldquo;{builtProjectName}&rdquo; (1:19) to Global Atlas
          </button>
        ) : (
          <div className="atlas19-hint-note">
            Build any country, region, or custom area at <strong>1:19</strong> scale, then click{" "}
            <strong>Add to 1:19 Global Atlas</strong> to snap it into{" "}
            <code className="mono">wf_earth19</code> with zero overlaps.
          </div>
        )}
      </div>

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

      {/* 33 Curated Full-1:19 Earth Regional Packs */}
      <div className="atlas19-section">
        <div className="atlas19-section-label">
          33 Full-1:19 Earth Regional Packs (All 6 Continents)
        </div>
        <div className="atlas19-continent-chips" role="tablist" aria-label="Filter 1:19 regions by continent">
          {CONTINENT_FILTERS.map((cont) => (
            <button
              key={cont}
              type="button"
              role="tab"
              aria-selected={continentFilter === cont}
              className={`stream-chip ${continentFilter === cont ? "active" : ""}`}
              onClick={() => setContinentFilter(cont)}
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
            return (
              <div
                key={reg.slug}
                className={`atlas19-region-card ${reg.built ? "built" : ""}`}
              >
                <div className="atlas19-region-top">
                  <span className="atlas19-region-name">
                    <code className="mono atlas19-tag">p{reg.part_tag}</code> {reg.name}
                  </span>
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
                  <span>PBF: {reg.pbf_key}</span>
                  {reg.pbf_cached && <span className="atlas19-cached-dot">cached</span>}
                </div>
                <div className="atlas19-region-actions">
                  <button
                    type="button"
                    className="btn secondary compact"
                    disabled={busy}
                    onClick={() => onFocusCatalogRegion(reg)}
                    title={`Load ${reg.name} on the map at full 1:19 scale ready to build & add`}
                  >
                    <MapPin size={12} />
                    Load 1:19 Region
                  </button>
                  {!reg.pbf_cached && (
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
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
