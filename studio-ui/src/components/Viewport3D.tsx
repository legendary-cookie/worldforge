import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import {
  ArrowsClockwise,
  Cube,
  GridFour,
  Hammer,
  MapTrifold,
  Polygon,
  SunHorizon,
} from "@phosphor-icons/react";

export const ALL_SECTORS_TILE_ID = "__all__";

export type LayerKey = "terrain" | "roads" | "buildings" | "water" | "rails";

const LAYER_OPTIONS: { key: LayerKey; label: string }[] = [
  { key: "terrain", label: "Terrain" },
  { key: "roads", label: "Roads" },
  { key: "buildings", label: "Buildings" },
  { key: "water", label: "Water" },
  { key: "rails", label: "Rails" },
];

interface Viewport3DProps {
  glbUrl: string | null;
  tiles: string[];
  activeTile: string;
  theme: "dark" | "light";
  busy: boolean;
  selectionName: string;
  onSelectTile: (tileId: string) => void;
  onQuickBuild: () => void;
  onBackToAtlas: () => void;
}

function disposeObject3D(root: THREE.Object3D) {
  root.traverse((obj) => {
    if (obj instanceof THREE.Mesh) {
      obj.geometry.dispose();
      const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
      for (const m of mats) {
        m.dispose();
      }
    }
  });
}

function applyLayerVisibility(
  root: THREE.Object3D,
  visibility: Record<LayerKey, boolean>
) {
  root.traverse((obj) => {
    const name = obj.name?.toLowerCase() ?? "";
    if (!name) return;
    for (const opt of LAYER_OPTIONS) {
      if (name === opt.key || name.startsWith(`${opt.key}_`) || name.startsWith(`${opt.key}-`)) {
        obj.visible = visibility[opt.key];
        break;
      }
    }
  });
}

export default function Viewport3D({
  glbUrl,
  tiles,
  activeTile,
  theme,
  busy,
  selectionName,
  onSelectTile,
  onQuickBuild,
  onBackToAtlas,
}: Viewport3DProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [status, setStatus] = useState<string>("");
  const [wireframe, setWireframe] = useState(false);
  const [showGrid, setShowGrid] = useState(true);
  const [daylightRig, setDaylightRig] = useState(false);
  const [layerVisible, setLayerVisible] = useState<Record<LayerKey, boolean>>({
    terrain: true,
    roads: true,
    buildings: true,
    water: true,
    rails: true,
  });

  const rendererRef = useRef<THREE.WebGLRenderer | null>(null);
  const sceneRef = useRef<THREE.Scene | null>(null);
  const cameraRef = useRef<THREE.PerspectiveCamera | null>(null);
  const controlsRef = useRef<OrbitControls | null>(null);
  const gridRef = useRef<THREE.GridHelper | null>(null);
  const hemiLightRef = useRef<THREE.HemisphereLight | null>(null);
  const keyLightRef = useRef<THREE.DirectionalLight | null>(null);
  const rimLightRef = useRef<THREE.DirectionalLight | null>(null);
  const currentModelRef = useRef<THREE.Object3D | null>(null);
  const modelBoundsRef = useRef<{ center: THREE.Vector3; maxDim: number } | null>(
    null
  );
  const wireframeRef = useRef(wireframe);
  wireframeRef.current = wireframe;
  const layerVisibleRef = useRef(layerVisible);
  layerVisibleRef.current = layerVisible;

  // Persistent WebGLRenderer, Scene, Camera, and OrbitControls across glbUrl swaps
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    let renderer: THREE.WebGLRenderer;
    try {
      renderer = new THREE.WebGLRenderer({ antialias: true, powerPreference: "high-performance" });
    } catch (err) {
      setStatus(`WebGL unavailable: ${String(err)}`);
      return;
    }

    const width = Math.max(host.clientWidth, 1);
    const height = Math.max(host.clientHeight, 1);

    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.toneMappingExposure = 1.08;
    renderer.setSize(width, height);

    const scene = new THREE.Scene();
    const bgHex = theme === "dark" ? "#070b10" : "#dde7f0";
    scene.background = new THREE.Color(bgHex);
    scene.fog = new THREE.FogExp2(bgHex, 0.000085);

    const camera = new THREE.PerspectiveCamera(48, width / height, 1, 60000);
    camera.position.set(1800, 1250, 2400);

    host.innerHTML = "";
    host.appendChild(renderer.domElement);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    controls.maxPolarAngle = Math.PI * 0.495;
    controls.target.set(1000, 0, 1000);
    controls.update();

    const hemi = new THREE.HemisphereLight(0xcbe8ff, 0x1e293b, 0.9);
    scene.add(hemi);

    const key = new THREE.DirectionalLight(0xfff4e0, 1.45);
    key.position.set(2400, 3800, 1600);
    scene.add(key);

    const rim = new THREE.DirectionalLight(0x5eead4, 0.42);
    rim.position.set(-2200, 1600, -1800);
    scene.add(rim);

    const grid = new THREE.GridHelper(
      4000,
      20,
      theme === "dark" ? 0x1f3a44 : 0x94a3b8,
      theme === "dark" ? 0x121c27 : 0xcbd5e1
    );
    grid.position.set(2000, 0, 2000);
    scene.add(grid);

    rendererRef.current = renderer;
    sceneRef.current = scene;
    cameraRef.current = camera;
    controlsRef.current = controls;
    gridRef.current = grid;
    hemiLightRef.current = hemi;
    keyLightRef.current = key;
    rimLightRef.current = rim;

    let rafId = 0;
    const animate = () => {
      rafId = requestAnimationFrame(animate);
      controls.update();
      renderer.render(scene, camera);
    };
    animate();

    const onResize = () => {
      if (!host) return;
      const w = Math.max(host.clientWidth, 1);
      const h = Math.max(host.clientHeight, 1);
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
    };
    window.addEventListener("resize", onResize);

    return () => {
      cancelAnimationFrame(rafId);
      window.removeEventListener("resize", onResize);
      if (currentModelRef.current) {
        scene.remove(currentModelRef.current);
        disposeObject3D(currentModelRef.current);
        currentModelRef.current = null;
      }
      controls.dispose();
      renderer.dispose();
      rendererRef.current = null;
      sceneRef.current = null;
      cameraRef.current = null;
      controlsRef.current = null;
      gridRef.current = null;
      hemiLightRef.current = null;
      keyLightRef.current = null;
      rimLightRef.current = null;
    };
  }, []);

  // Sync atmosphere, lighting rig, and grid colors on theme or daylight toggle
  useEffect(() => {
    const scene = sceneRef.current;
    const hemi = hemiLightRef.current;
    const key = keyLightRef.current;
    const rim = rimLightRef.current;
    if (!scene || !hemi || !key || !rim) return;

    const isBright = theme === "light" || daylightRig;
    const bgHex = isBright ? "#dbe7f2" : "#070b10";
    scene.background = new THREE.Color(bgHex);
    scene.fog = new THREE.FogExp2(bgHex, isBright ? 0.000055 : 0.000085);

    hemi.intensity = isBright ? 1.15 : 0.85;
    key.intensity = isBright ? 1.65 : 1.4;
    rim.intensity = isBright ? 0.25 : 0.45;

    if (gridRef.current) {
      scene.remove(gridRef.current);
      gridRef.current.geometry.dispose();
      const mats = Array.isArray(gridRef.current.material)
        ? gridRef.current.material
        : [gridRef.current.material];
      for (const m of mats) m.dispose();
      const nextGrid = new THREE.GridHelper(
        4000,
        20,
        isBright ? 0x64748b : 0x1f3a44,
        isBright ? 0xcbd5e1 : 0x121c27
      );
      nextGrid.position.set(2000, 0, 2000);
      nextGrid.visible = showGrid;
      scene.add(nextGrid);
      gridRef.current = nextGrid;
    }
  }, [theme, daylightRig]);

  useEffect(() => {
    if (gridRef.current) {
      gridRef.current.visible = showGrid;
    }
  }, [showGrid]);

  // Swap GLTF model in-place with cancellation guard & full GPU disposal
  useEffect(() => {
    const scene = sceneRef.current;
    const camera = cameraRef.current;
    const controls = controlsRef.current;
    if (!scene || !camera || !controls) return;

    if (!glbUrl) {
      if (currentModelRef.current) {
        scene.remove(currentModelRef.current);
        disposeObject3D(currentModelRef.current);
        currentModelRef.current = null;
        modelBoundsRef.current = null;
      }
      setStatus("");
      return;
    }

    let cancelled = false;
    setStatus("Loading 3D sector mesh...");
    const loader = new GLTFLoader();
    loader.load(
      glbUrl,
      (gltf) => {
        if (cancelled) {
          disposeObject3D(gltf.scene);
          return;
        }
        if (currentModelRef.current) {
          scene.remove(currentModelRef.current);
          disposeObject3D(currentModelRef.current);
          currentModelRef.current = null;
        }

        gltf.scene.traverse((obj) => {
          if (obj instanceof THREE.Mesh) {
            if (!obj.geometry.attributes.normal) {
              obj.geometry.computeVertexNormals();
            }
            const hasVertexColors = Boolean(obj.geometry.attributes.color);
            const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
            for (const mat of mats) {
              if (mat instanceof THREE.MeshStandardMaterial) {
                mat.side = THREE.DoubleSide;
                mat.wireframe = wireframeRef.current;
                if (hasVertexColors) {
                  mat.vertexColors = true;
                  mat.needsUpdate = true;
                }
              }
            }
          }
        });

        applyLayerVisibility(gltf.scene, layerVisibleRef.current);

        scene.add(gltf.scene);
        currentModelRef.current = gltf.scene;

        const box = new THREE.Box3().setFromObject(gltf.scene);
        const center = box.getCenter(new THREE.Vector3());
        const size = box.getSize(new THREE.Vector3());
        const maxDim = Math.max(size.x, size.y, size.z, 250);
        modelBoundsRef.current = { center, maxDim };

        controls.target.copy(center);
        camera.position.set(
          center.x + maxDim * 0.65,
          center.y + maxDim * 0.45,
          center.z + maxDim * 0.65
        );
        controls.update();
        setStatus("");
      },
      undefined,
      (err) => {
        if (!cancelled) {
          setStatus(`Failed to load 3D tile: ${String(err)}`);
        }
      }
    );

    return () => {
      cancelled = true;
    };
  }, [glbUrl]);

  useEffect(() => {
    if (!currentModelRef.current) return;
    currentModelRef.current.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
        for (const mat of mats) {
          if (mat instanceof THREE.MeshStandardMaterial) {
            mat.wireframe = wireframe;
          }
        }
      }
    });
  }, [wireframe]);

  useEffect(() => {
    if (!currentModelRef.current) return;
    applyLayerVisibility(currentModelRef.current, layerVisible);
  }, [layerVisible]);

  const toggleLayer = (key: LayerKey) => {
    setLayerVisible((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const setCameraPreset = (preset: "iso" | "top") => {
    const camera = cameraRef.current;
    const controls = controlsRef.current;
    if (!camera || !controls) return;
    const bounds = modelBoundsRef.current ?? {
      center: new THREE.Vector3(2000, 0, 2000),
      maxDim: 3200,
    };
    controls.target.copy(bounds.center);
    if (preset === "top") {
      camera.position.set(
        bounds.center.x,
        bounds.center.y + bounds.maxDim * 1.15,
        bounds.center.z + 12
      );
    } else {
      camera.position.set(
        bounds.center.x + bounds.maxDim * 0.65,
        bounds.center.y + bounds.maxDim * 0.45,
        bounds.center.z + bounds.maxDim * 0.65
      );
    }
    controls.update();
  };

  return (
    <div className="viewport">
      <div className="viewport-controls" role="toolbar" aria-label="3D Viewport controls">
        {tiles.length > 1 && (
          <>
            <select
              className="ctrl-select"
              aria-label="Active sector"
              value={activeTile}
              onChange={(e) => onSelectTile(e.target.value)}
            >
              <option value={ALL_SECTORS_TILE_ID}>All Sectors (Stitched)</option>
              {tiles.map((t) => (
                <option key={t} value={t}>
                  Sector {t}
                </option>
              ))}
            </select>
            <span className="ctrl-divider" aria-hidden="true" />
          </>
        )}
        <button
          type="button"
          className="ctrl-btn"
          onClick={() => setCameraPreset("iso")}
          title="Isometric studio camera"
        >
          <ArrowsClockwise size={14} />
          Iso
        </button>
        <button
          type="button"
          className="ctrl-btn"
          onClick={() => setCameraPreset("top")}
          title="Top-down orthographic angle"
        >
          Top
        </button>
        <span className="ctrl-divider" aria-hidden="true" />
        <button
          type="button"
          aria-pressed={wireframe}
          className={`ctrl-btn ${wireframe ? "active" : ""}`}
          onClick={() => setWireframe((w) => !w)}
        >
          <Polygon size={14} />
          Wireframe
        </button>
        <button
          type="button"
          aria-pressed={showGrid}
          className={`ctrl-btn ${showGrid ? "active" : ""}`}
          onClick={() => setShowGrid((g) => !g)}
        >
          <GridFour size={14} />
          Grid
        </button>
        <button
          type="button"
          aria-pressed={daylightRig}
          className={`ctrl-btn ${daylightRig ? "active" : ""}`}
          onClick={() => setDaylightRig((d) => !d)}
        >
          <SunHorizon size={14} />
          Daylight
        </button>
      </div>

      {glbUrl && (
        <div className="viewport-layers-bar" role="toolbar" aria-label="Layer visibility">
          {LAYER_OPTIONS.map((layer) => (
            <button
              key={layer.key}
              type="button"
              aria-pressed={layerVisible[layer.key]}
              className={`layer-pill ${layerVisible[layer.key] ? "active" : ""}`}
              onClick={() => toggleLayer(layer.key)}
            >
              {layer.label}
            </button>
          ))}
        </div>
      )}

      <div ref={hostRef} style={{ width: "100%", height: "100%" }} />

      {(!glbUrl || status) && (
        <div className="viewport-overlay">
          <div className="viewport-card">
            <div className="viewport-card-icon">
              <Cube size={22} weight="duotone" />
            </div>
            <h3>{status ? "Preparing 3D Preview" : "No 3D Terrain Built Yet"}</h3>
            <p>
              {status ||
                `Build "${selectionName}" to inspect real elevation terrain, roads, water, and structures in 3D.`}
            </p>
            {!status && (
              <div className="btn-row-2" style={{ width: "100%", marginTop: 4 }}>
                <button
                  type="button"
                  className="btn secondary"
                  onClick={onBackToAtlas}
                >
                  <MapTrifold size={14} />
                  2D Atlas
                </button>
                <button
                  type="button"
                  className="btn"
                  onClick={onQuickBuild}
                  disabled={busy}
                >
                  <Hammer size={14} />
                  Build Now
                </button>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
