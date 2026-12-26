import { useCallback, useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import {
  ArrowsClockwise,
  Buildings,
  Car,
  Cube,
  GridFour,
  Hammer,
  MapTrifold,
  Path as PathIcon,
  Pause,
  Play,
  Polygon,
  SunHorizon,
  X,
} from "@phosphor-icons/react";
import {
  InspectedPointResponse,
  getProjectRoute3D,
  inspectProjectPoint,
} from "../api";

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
  projectId?: string | null;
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
  const seenTextures = new Set<THREE.Texture>();
  const seenMaterials = new Set<THREE.Material>();
  const seenGeometries = new Set<THREE.BufferGeometry>();
  const texSlots = [
    "map",
    "normalMap",
    "roughnessMap",
    "metalnessMap",
    "emissiveMap",
    "aoMap",
    "alphaMap",
    "bumpMap",
    "lightMap",
  ] as const;

  root.traverse((obj) => {
    if (obj instanceof THREE.Mesh) {
      if (obj.geometry && !seenGeometries.has(obj.geometry)) {
        seenGeometries.add(obj.geometry);
        obj.geometry.dispose();
      }
      const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
      for (const m of mats) {
        if (!m || seenMaterials.has(m)) continue;
        seenMaterials.add(m);
        const rec = m as unknown as Record<string, unknown>;
        for (const slot of texSlots) {
          const tex = rec[slot];
          if (tex instanceof THREE.Texture && !seenTextures.has(tex)) {
            seenTextures.add(tex);
            const img = tex.image as { close?: () => void } | null;
            if (img && typeof img.close === "function") {
              try {
                img.close();
              } catch {}
            }
            tex.dispose();
          }
        }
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
      if (
        name === opt.key ||
        name.startsWith(`${opt.key}_`) ||
        name.startsWith(`${opt.key}-`)
      ) {
        obj.visible = visibility[opt.key];
        break;
      }
    }
  });
}

function isObjectVisibleInHierarchy(obj: THREE.Object3D): boolean {
  let cur: THREE.Object3D | null = obj;
  while (cur) {
    if (!cur.visible) return false;
    cur = cur.parent;
  }
  return true;
}

function collectVisibleMeshes(root: THREE.Object3D): THREE.Mesh[] {
  const meshes: THREE.Mesh[] = [];
  root.traverse((obj) => {
    if (obj instanceof THREE.Mesh && isObjectVisibleInHierarchy(obj)) {
      meshes.push(obj);
    }
  });
  return meshes;
}

function createSkyDome(): {
  mesh: THREE.Mesh;
  uniforms: Record<string, THREE.IUniform>;
} {
  const uniforms: Record<string, THREE.IUniform> = {
    topColor: { value: new THREE.Color("#0a1426") },
    horizonColor: { value: new THREE.Color("#18283e") },
    bottomColor: { value: new THREE.Color("#070b10") },
    sunDir: { value: new THREE.Vector3(0.55, 0.72, 0.42).normalize() },
    sunColor: { value: new THREE.Color("#ffe7b8") },
    sunStrength: { value: 0.25 },
  };
  const mat = new THREE.ShaderMaterial({
    side: THREE.BackSide,
    depthWrite: false,
    fog: false,
    uniforms,
    vertexShader: `
      varying vec3 vDir;
      void main() {
        vDir = normalize(position);
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: `
      uniform vec3 topColor;
      uniform vec3 horizonColor;
      uniform vec3 bottomColor;
      uniform vec3 sunDir;
      uniform vec3 sunColor;
      uniform float sunStrength;
      varying vec3 vDir;
      void main() {
        float h = vDir.y;
        vec3 col = h >= 0.0
          ? mix(horizonColor, topColor, pow(clamp(h, 0.0, 1.0), 0.58))
          : mix(horizonColor, bottomColor, pow(clamp(-h, 0.0, 1.0), 0.45));
        float sunAmt = max(dot(normalize(vDir), normalize(sunDir)), 0.0);
        col += sunColor * (pow(sunAmt, 36.0) * 0.45 + pow(sunAmt, 420.0) * 1.45) * sunStrength;
        gl_FragColor = vec4(col, 1.0);
      }
    `,
  });
  const mesh = new THREE.Mesh(new THREE.SphereGeometry(26000, 32, 18), mat);
  mesh.frustumCulled = false;
  mesh.renderOrder = -1;
  return { mesh, uniforms };
}

function formatHourLabel(hour: number): string {
  const wrapped = ((hour % 24) + 24) % 24;
  const hh = Math.floor(wrapped);
  const mm = Math.round((wrapped - hh) * 60) % 60;
  return `${String(hh).padStart(2, "0")}:${String(mm).padStart(2, "0")}`;
}

function computeNightGlowFactor(hour: number): number {
  if (hour >= 7.0 && hour <= 17.5) return 0.0;
  if (hour > 17.5 && hour < 20.0) return (hour - 17.5) / 2.5;
  if (hour > 5.0 && hour < 7.0) return (7.0 - hour) / 2.0;
  return 1.0;
}

export default function Viewport3D({
  glbUrl,
  projectId = null,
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
  const [timeOfDay, setTimeOfDay] = useState<number>(13.5);
  const [streetMode, setStreetMode] = useState(false);
  const [flythroughActive, setFlythroughActive] = useState(false);
  const [flythroughPaused, setFlythroughPaused] = useState(false);
  const [flythroughProgress, setFlythroughProgress] = useState(0);
  const [route3dPoints, setRoute3dPoints] = useState<[number, number, number][]>([]);
  const [route3dSource, setRoute3dSource] = useState<"route" | "road_spine" | "none">("none");
  const [modelReadyForContext, setModelReadyForContext] = useState(false);
  const [inspectedPoint, setInspectedPoint] = useState<InspectedPointResponse | null>(null);
  const [inspectLoading, setInspectLoading] = useState(false);
  const [layerVisible, setLayerVisible] = useState<Record<LayerKey, boolean>>({
    terrain: true,
    roads: true,
    buildings: true,
    water: true,
    rails: true,
  });

  const activeContextKey = `${projectId ?? ""}|${activeTile}|${glbUrl ?? ""}`;

  const rendererRef = useRef<THREE.WebGLRenderer | null>(null);
  const sceneRef = useRef<THREE.Scene | null>(null);
  const cameraRef = useRef<THREE.PerspectiveCamera | null>(null);
  const controlsRef = useRef<OrbitControls | null>(null);
  const gridRef = useRef<THREE.GridHelper | null>(null);
  const skyRef = useRef<{
    mesh: THREE.Mesh;
    uniforms: Record<string, THREE.IUniform>;
  } | null>(null);
  const hemiLightRef = useRef<THREE.HemisphereLight | null>(null);
  const keyLightRef = useRef<THREE.DirectionalLight | null>(null);
  const rimLightRef = useRef<THREE.DirectionalLight | null>(null);
  const currentModelRef = useRef<THREE.Object3D | null>(null);
  const loadedModelKeyRef = useRef<string>("");
  const activeContextKeyRef = useRef<string>(activeContextKey);
  activeContextKeyRef.current = activeContextKey;
  const groundMeshesRef = useRef<THREE.Mesh[]>([]);
  const buildingWallMatsRef = useRef<THREE.MeshStandardMaterial[]>([]);
  const routeCurveRef = useRef<THREE.CatmullRomCurve3 | null>(null);
  const flyProgressRef = useRef<number>(0);
  const flyActiveRef = useRef<boolean>(false);
  const flyPausedRef = useRef<boolean>(false);
  const modelBoundsRef = useRef<{
    center: THREE.Vector3;
    maxDim: number;
    minY: number;
  } | null>(null);

  const wireframeRef = useRef(wireframe);
  wireframeRef.current = wireframe;
  const showGridRef = useRef(showGrid);
  showGridRef.current = showGrid;
  const layerVisibleRef = useRef(layerVisible);
  layerVisibleRef.current = layerVisible;
  const streetModeRef = useRef(streetMode);
  streetModeRef.current = streetMode;
  flyActiveRef.current = flythroughActive;
  flyPausedRef.current = flythroughPaused;
  const timeOfDayRef = useRef(timeOfDay);
  timeOfDayRef.current = timeOfDay;
  const projectIdRef = useRef(projectId);
  projectIdRef.current = projectId;
  const activeTileRef = useRef(activeTile);
  activeTileRef.current = activeTile;
  const inspectSeqRef = useRef(0);
  const inspectAbortRef = useRef<AbortController | null>(null);

  const keysHeldRef = useRef<Set<string>>(new Set());
  const streetAnglesRef = useRef<{
    yaw: number;
    pitch: number;
    dragging: boolean;
    lastX: number;
    lastY: number;
  }>({
    yaw: 0,
    pitch: -0.04,
    dragging: false,
    lastX: 0,
    lastY: 0,
  });

  const cancelPendingInspection = useCallback(() => {
    inspectSeqRef.current += 1;
    if (inspectAbortRef.current) {
      inspectAbortRef.current.abort();
      inspectAbortRef.current = null;
    }
    setInspectLoading(false);
    setInspectedPoint(null);
  }, []);

  // Shared 24-hour lighting + sun shadow frustum calculator (called on time/theme changes AND after model load!)
  const applyLighting = useCallback((hourInput: number) => {
    const scene = sceneRef.current;
    const hemi = hemiLightRef.current;
    const key = keyLightRef.current;
    const rim = rimLightRef.current;
    const sky = skyRef.current;
    if (!scene || !hemi || !key || !rim || !sky) return;

    const hour = ((hourInput % 24) + 24) % 24;
    const sunAngle = ((hour - 6.0) / 12.0) * Math.PI;
    const sunSin = Math.sin(sunAngle);
    const sunCos = Math.cos(sunAngle);
    const dayFactor = Math.max(0, Math.min(1, (sunSin + 0.12) / 0.85));
    const goldenFactor = Math.max(0, 1.0 - Math.abs(sunSin - 0.16) / 0.28);
    const nightGlow = computeNightGlowFactor(hour);

    const center =
      modelBoundsRef.current?.center ?? new THREE.Vector3(2000, 0, 2000);
    const maxDim = modelBoundsRef.current?.maxDim ?? 3200;
    const span = Math.min(Math.max(maxDim * 0.9, 1200), 4400);

    const dirX = sunCos * 0.82;
    const dirY = Math.max(0.14, Math.abs(sunSin) * 0.88 + 0.08);
    const dirZ = 0.42;
    sky.uniforms.sunDir.value
      .set(dirX, sunSin >= -0.08 ? dirY : 0.62, dirZ)
      .normalize();

    const nightTop = new THREE.Color("#050912");
    const dayTop = new THREE.Color("#2f72c0");
    const goldenTop = new THREE.Color("#294a7a");
    const topCol = nightTop
      .clone()
      .lerp(dayTop, dayFactor)
      .lerp(goldenTop, goldenFactor * 0.55);

    const nightHor = new THREE.Color("#112034");
    const dayHor = new THREE.Color("#cde2f6");
    const goldenHor = new THREE.Color("#f5af6c");
    const horCol = nightHor
      .clone()
      .lerp(dayHor, dayFactor)
      .lerp(goldenHor, goldenFactor * 0.85);

    const nightBot = new THREE.Color("#05080d");
    const dayBot = new THREE.Color("#7d93a8");
    const goldenBot = new THREE.Color("#4d3930");
    const botCol = nightBot
      .clone()
      .lerp(dayBot, dayFactor)
      .lerp(goldenBot, goldenFactor * 0.65);

    scene.background = horCol.clone();
    scene.fog = new THREE.FogExp2(
      horCol.getHex(),
      0.000052 + (1 - dayFactor) * 0.000035 + goldenFactor * 0.000018
    );
    sky.uniforms.topColor.value.copy(topCol);
    sky.uniforms.horizonColor.value.copy(horCol);
    sky.uniforms.bottomColor.value.copy(botCol);
    sky.uniforms.sunColor.value
      .set("#fff7e2")
      .lerp(new THREE.Color("#ffbe68"), goldenFactor)
      .lerp(new THREE.Color("#94d2ff"), nightGlow * 0.85);
    sky.uniforms.sunStrength.value =
      0.30 + dayFactor * 0.60 + goldenFactor * 0.30;

    hemi.color
      .set("#8ab8e6")
      .lerp(new THREE.Color("#d8eeff"), dayFactor)
      .lerp(new THREE.Color("#ffd7a3"), goldenFactor * 0.7);
    hemi.groundColor
      .set("#141e2b")
      .lerp(new THREE.Color("#4a5562"), dayFactor)
      .lerp(new THREE.Color("#3f3444"), goldenFactor * 0.5);
    hemi.intensity = 0.75 + dayFactor * 0.42;

    const halfSpan = Math.min(Math.max(maxDim * 0.62, 600), 4200);
    key.shadow.camera.left = -halfSpan;
    key.shadow.camera.right = halfSpan;
    key.shadow.camera.top = halfSpan;
    key.shadow.camera.bottom = -halfSpan;
    key.shadow.camera.updateProjectionMatrix();

    key.color
      .set("#cfe3ff")
      .lerp(new THREE.Color("#fff6e8"), dayFactor)
      .lerp(new THREE.Color("#ffba6b"), goldenFactor * 0.85);
    key.intensity = 1.15 + dayFactor * 0.78 + goldenFactor * 0.25;
    key.position.set(
      center.x + dirX * span * 1.1,
      center.y + dirY * span * 1.25,
      center.z + dirZ * span * 1.1
    );
    key.target.position.copy(center);
    key.target.updateMatrixWorld();

    rim.color
      .set("#2dd4bf")
      .lerp(new THREE.Color("#9ec5e8"), dayFactor)
      .lerp(new THREE.Color("#7aa7e8"), goldenFactor * 0.5);
    rim.intensity = 0.52 - dayFactor * 0.20 + goldenFactor * 0.12;

    for (const mat of buildingWallMatsRef.current) {
      if (nightGlow > 0.02) {
        mat.emissive.set("#f2b65c");
        mat.emissiveIntensity = nightGlow * 0.42;
      } else {
        mat.emissive.set("#000000");
        mat.emissiveIntensity = 0.0;
      }
    }

    const isBright = dayFactor > 0.35;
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
      nextGrid.position.set(
        center.x,
        (modelBoundsRef.current?.minY ?? 0) - 0.5,
        center.z
      );
      nextGrid.visible = showGridRef.current;
      scene.add(nextGrid);
      gridRef.current = nextGrid;
    }
  }, []);

  // Load 3D route spline whenever project/tile/glbUrl changes, immediately clearing stale curves & cancelling stale inspector calls!
  useEffect(() => {
    setFlythroughActive(false);
    setFlythroughPaused(false);
    setFlythroughProgress(0);
    flyProgressRef.current = 0;
    setRoute3dPoints([]);
    setRoute3dSource("none");
    routeCurveRef.current = null;
    cancelPendingInspection();

    if (!projectId || !glbUrl) {
      return;
    }
    const ctrl = new AbortController();
    getProjectRoute3D(projectId, activeTile, ctrl.signal)
      .then((res) => {
        if (ctrl.signal.aborted) return;
        if (res.points.length >= 2) {
          const vecs = res.points.map(
            ([x, y, z]) => new THREE.Vector3(x, y, z)
          );
          routeCurveRef.current = new THREE.CatmullRomCurve3(
            vecs,
            false,
            "centripetal",
            0.35
          );
          setRoute3dPoints(res.points);
          setRoute3dSource(res.source);
        } else {
          routeCurveRef.current = null;
          setRoute3dPoints([]);
          setRoute3dSource("none");
          setFlythroughActive(false);
        }
      })
      .catch(() => {
        if (!ctrl.signal.aborted) {
          routeCurveRef.current = null;
          setRoute3dPoints([]);
          setRoute3dSource("none");
          setFlythroughActive(false);
        }
      });
    return () => {
      ctrl.abort();
    };
  }, [projectId, activeTile, glbUrl, cancelPendingInspection]);

  // Persistent WebGLRenderer (with soft PCF sun shadows & procedural Sky Dome), Scene, Camera, OrbitControls
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    let renderer: THREE.WebGLRenderer;
    try {
      renderer = new THREE.WebGLRenderer({
        antialias: true,
        powerPreference: "high-performance",
      });
    } catch (err) {
      setStatus(`WebGL unavailable: ${String(err)}`);
      return;
    }

    const width = Math.max(host.clientWidth, 1);
    const height = Math.max(host.clientHeight, 1);

    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.toneMappingExposure = 1.06;
    renderer.shadowMap.enabled = true;
    renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    renderer.setSize(width, height);

    const scene = new THREE.Scene();
    const bgHex = theme === "dark" ? "#0a121d" : "#cfe2f5";
    scene.background = new THREE.Color(bgHex);
    scene.fog = new THREE.FogExp2(bgHex, 0.000055);

    const camera = new THREE.PerspectiveCamera(50, width / height, 0.4, 60000);
    camera.position.set(1800, 1250, 2400);

    const sky = createSkyDome();
    scene.add(sky.mesh);

    host.innerHTML = "";
    host.appendChild(renderer.domElement);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    controls.maxPolarAngle = Math.PI * 0.495;
    controls.target.set(1000, 0, 1000);
    controls.update();

    const hemi = new THREE.HemisphereLight(0xd4ecff, 0x2a3545, 1.05);
    scene.add(hemi);

    const key = new THREE.DirectionalLight(0xfff5e4, 1.75);
    key.position.set(2400, 3200, 1800);
    key.castShadow = true;
    key.shadow.mapSize.set(2048, 2048);
    key.shadow.bias = -0.0005;
    key.shadow.normalBias = 0.45;
    key.shadow.camera.near = 100;
    key.shadow.camera.far = 14000;
    key.shadow.camera.left = -2600;
    key.shadow.camera.right = 2600;
    key.shadow.camera.top = 2600;
    key.shadow.camera.bottom = -2600;
    scene.add(key);
    scene.add(key.target);

    const rim = new THREE.DirectionalLight(0x6ee7d8, 0.32);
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
    skyRef.current = sky;
    hemiLightRef.current = hemi;
    keyLightRef.current = key;
    rimLightRef.current = rim;

    const raycaster = new THREE.Raycaster();
    const downDir = new THREE.Vector3(0, -1, 0);
    const forwardVec = new THREE.Vector3();
    const rightVec = new THREE.Vector3();
    const flyPos = new THREE.Vector3();
    const flyLook = new THREE.Vector3();
    let lastTs = performance.now();
    let lastUiSyncTs = 0;
    let rafId = 0;

    const animate = (now: number) => {
      rafId = requestAnimationFrame(animate);
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;

      if (flyActiveRef.current && routeCurveRef.current) {
        const curve = routeCurveRef.current;
        if (!flyPausedRef.current) {
          const totalLen = Math.max(curve.getLength(), 100);
          const speedMps = Math.min(180, Math.max(42, totalLen / 28));
          flyProgressRef.current += (speedMps / totalLen) * dt;
          if (flyProgressRef.current >= 1.0) {
            flyProgressRef.current = 0.0;
          }
          if (now - lastUiSyncTs > 120) {
            lastUiSyncTs = now;
            setFlythroughProgress(flyProgressRef.current);
          }
        }
        const t = Math.max(0, Math.min(0.999, flyProgressRef.current));
        const tAhead = Math.min(0.9995, t + 0.035);
        curve.getPointAt(t, flyPos);
        curve.getPointAt(tAhead, flyLook);
        camera.position.set(flyPos.x, flyPos.y + 92, flyPos.z);
        camera.lookAt(flyLook.x, flyLook.y + 18, flyLook.z);
      } else if (streetModeRef.current) {
        const st = streetAnglesRef.current;
        const speed =
          keysHeldRef.current.has("ShiftLeft") ||
          keysHeldRef.current.has("ShiftRight")
            ? 95
            : 28;
        const euler = new THREE.Euler(st.pitch, st.yaw, 0, "YXZ");
        camera.quaternion.setFromEuler(euler);
        forwardVec
          .set(0, 0, -1)
          .applyEuler(new THREE.Euler(0, st.yaw, 0, "YXZ"));
        rightVec.set(1, 0, 0).applyEuler(new THREE.Euler(0, st.yaw, 0, "YXZ"));

        const held = keysHeldRef.current;
        if (held.has("KeyW") || held.has("ArrowUp"))
          camera.position.addScaledVector(forwardVec, speed * dt);
        if (held.has("KeyS") || held.has("ArrowDown"))
          camera.position.addScaledVector(forwardVec, -speed * dt);
        if (held.has("KeyD") || held.has("ArrowRight"))
          camera.position.addScaledVector(rightVec, speed * dt);
        if (held.has("KeyA") || held.has("ArrowLeft"))
          camera.position.addScaledVector(rightVec, -speed * dt);
        if (held.has("KeyE")) camera.position.y += 18 * dt;
        if (held.has("KeyQ"))
          camera.position.y = Math.max(
            (modelBoundsRef.current?.minY ?? 0) + 1.8,
            camera.position.y - 18 * dt
          );

        if (
          groundMeshesRef.current.length > 0 &&
          !held.has("KeyE") &&
          !held.has("KeyQ")
        ) {
          const curGroundY = camera.position.y - 2.8;
          raycaster.set(
            new THREE.Vector3(
              camera.position.x,
              curGroundY + 12,
              camera.position.z
            ),
            downDir
          );
          const hits = raycaster.intersectObjects(
            groundMeshesRef.current,
            false
          );
          let bestHitY: number | null = null;
          let bestDelta = 6.5;
          for (const h of hits) {
            const dy = Math.abs(h.point.y - curGroundY);
            if (dy < bestDelta) {
              bestDelta = dy;
              bestHitY = h.point.y;
            }
          }
          if (bestHitY === null && hits.length > 0) {
            bestHitY = hits[hits.length - 1].point.y;
          }
          if (bestHitY !== null) {
            const targetY = bestHitY + 2.8;
            camera.position.y +=
              (targetY - camera.position.y) * Math.min(1, dt * 8);
          }
        }
      } else {
        controls.update();
      }

      sky.mesh.position.copy(camera.position);
      renderer.render(scene, camera);
    };
    rafId = requestAnimationFrame(animate);

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.code === "Escape") {
        if (flyActiveRef.current) setFlythroughActive(false);
        if (streetModeRef.current) setStreetMode(false);
        return;
      }
      if (!streetModeRef.current) return;
      if (
        [
          "KeyW",
          "KeyA",
          "KeyS",
          "KeyD",
          "KeyQ",
          "KeyE",
          "ArrowUp",
          "ArrowDown",
          "ArrowLeft",
          "ArrowRight",
          "ShiftLeft",
          "ShiftRight",
        ].includes(e.code)
      ) {
        keysHeldRef.current.add(e.code);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      keysHeldRef.current.delete(e.code);
    };

    let orbitClickStart: { x: number; y: number; btn: number } | null = null;
    const clickRay = new THREE.Raycaster();
    const ndc = new THREE.Vector2();

    const onPointerDown = (e: PointerEvent) => {
      if (streetModeRef.current) {
        streetAnglesRef.current.dragging = true;
        streetAnglesRef.current.lastX = e.clientX;
        streetAnglesRef.current.lastY = e.clientY;
        return;
      }
      if (e.button === 0 && !flyActiveRef.current) {
        orbitClickStart = { x: e.clientX, y: e.clientY, btn: e.button };
      }
    };
    const onPointerMove = (e: PointerEvent) => {
      if (!streetModeRef.current || !streetAnglesRef.current.dragging) return;
      const dx = e.clientX - streetAnglesRef.current.lastX;
      const dy = e.clientY - streetAnglesRef.current.lastY;
      streetAnglesRef.current.lastX = e.clientX;
      streetAnglesRef.current.lastY = e.clientY;
      streetAnglesRef.current.yaw -= dx * 0.0042;
      streetAnglesRef.current.pitch = Math.max(
        -0.85,
        Math.min(0.85, streetAnglesRef.current.pitch - dy * 0.0038)
      );
    };
    const onPointerUp = (e: PointerEvent) => {
      streetAnglesRef.current.dragging = false;
      const expectedCtx = activeContextKeyRef.current;
      if (
        orbitClickStart &&
        !streetModeRef.current &&
        !flyActiveRef.current &&
        currentModelRef.current &&
        projectIdRef.current &&
        loadedModelKeyRef.current === expectedCtx
      ) {
        const moveDist = Math.hypot(
          e.clientX - orbitClickStart.x,
          e.clientY - orbitClickStart.y
        );
        orbitClickStart = null;
        if (moveDist < 5) {
          const rect = renderer.domElement.getBoundingClientRect();
          if (rect.width > 0 && rect.height > 0) {
            ndc.set(
              ((e.clientX - rect.left) / rect.width) * 2 - 1,
              -((e.clientY - rect.top) / rect.height) * 2 + 1
            );
            clickRay.setFromCamera(ndc, camera);
            // Raycast strictly against meshes whose entire ancestor hierarchy is visible (never hidden layers!)
            const visibleMeshes = collectVisibleMeshes(currentModelRef.current);
            const hits = clickRay.intersectObjects(visibleMeshes, false);
            if (hits.length > 0) {
              const hitPt = hits[0].point;
              if (inspectAbortRef.current) {
                inspectAbortRef.current.abort();
              }
              const ctrl = new AbortController();
              inspectAbortRef.current = ctrl;
              const seq = ++inspectSeqRef.current;
              setInspectLoading(true);
              inspectProjectPoint(
                projectIdRef.current,
                hitPt.x,
                hitPt.z,
                activeTileRef.current,
                ctrl.signal
              )
                .then((info) => {
                  if (
                    ctrl.signal.aborted ||
                    seq !== inspectSeqRef.current ||
                    activeContextKeyRef.current !== expectedCtx
                  ) {
                    return;
                  }
                  if (info.building || info.nearest_road) {
                    setInspectedPoint(info);
                  } else {
                    setInspectedPoint(null);
                  }
                })
                .catch(() => {
                  if (seq === inspectSeqRef.current && !ctrl.signal.aborted) {
                    setInspectedPoint(null);
                  }
                })
                .finally(() => {
                  if (seq === inspectSeqRef.current) {
                    setInspectLoading(false);
                  }
                });
            }
          }
        }
      } else {
        orbitClickStart = null;
      }
    };

    const dom = renderer.domElement;
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    dom.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);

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
      if (inspectAbortRef.current) {
        inspectAbortRef.current.abort();
        inspectAbortRef.current = null;
      }
      inspectSeqRef.current += 1;
      window.removeEventListener("resize", onResize);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      dom.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      if (currentModelRef.current) {
        scene.remove(currentModelRef.current);
        disposeObject3D(currentModelRef.current);
        currentModelRef.current = null;
      }
      loadedModelKeyRef.current = "";
      groundMeshesRef.current = [];
      buildingWallMatsRef.current = [];
      if (gridRef.current) {
        scene.remove(gridRef.current);
        gridRef.current.geometry.dispose();
        const gm = gridRef.current.material;
        if (Array.isArray(gm)) gm.forEach((m) => m.dispose());
        else gm.dispose();
      }
      key.shadow.map?.dispose();
      sky.mesh.geometry.dispose();
      (sky.mesh.material as THREE.Material).dispose();
      controls.dispose();
      renderer.dispose();
      rendererRef.current = null;
      sceneRef.current = null;
      cameraRef.current = null;
      controlsRef.current = null;
      gridRef.current = null;
      skyRef.current = null;
      hemiLightRef.current = null;
      keyLightRef.current = null;
      rimLightRef.current = null;
    };
  }, []);

  // Sync OrbitControls enabled state with Street-Level Drive / Route Flythrough modes
  useEffect(() => {
    const controls = controlsRef.current;
    if (controls) {
      controls.enabled = !streetMode && !flythroughActive;
    }
    if (!streetMode) {
      keysHeldRef.current.clear();
    }
  }, [streetMode, flythroughActive]);

  // Continuous 24h solar elevation, procedural sky dome, directional shadows & night building window glow!
  useEffect(() => {
    applyLighting(timeOfDay);
  }, [theme, timeOfDay, applyLighting]);

  useEffect(() => {
    if (gridRef.current) {
      gridRef.current.visible = showGrid;
    }
  }, [showGrid]);

  // Swap GLTF model in-place with cancellation guard, shadow casting & full GPU disposal
  useEffect(() => {
    const scene = sceneRef.current;
    const camera = cameraRef.current;
    const controls = controlsRef.current;
    if (!scene || !camera || !controls) return;

    loadedModelKeyRef.current = "";
    setModelReadyForContext(false);
    cancelPendingInspection();

    if (!glbUrl) {
      if (currentModelRef.current) {
        scene.remove(currentModelRef.current);
        disposeObject3D(currentModelRef.current);
        currentModelRef.current = null;
        modelBoundsRef.current = null;
      }
      groundMeshesRef.current = [];
      buildingWallMatsRef.current = [];
      setStreetMode(false);
      setFlythroughActive(false);
      setStatus("");
      return;
    }

    const expectedCtx = activeContextKey;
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

        const cachedGround: THREE.Mesh[] = [];
        const wallMats: THREE.MeshStandardMaterial[] = [];

        gltf.scene.traverse((obj) => {
          if (obj instanceof THREE.Mesh) {
            if (!obj.geometry.attributes.normal) {
              obj.geometry.computeVertexNormals();
            }
            const nm = obj.name.toLowerCase();
            if (nm.includes("road") || nm.includes("terrain")) {
              cachedGround.push(obj);
            }
            obj.castShadow = !nm.includes("water") && !nm.includes("terrain");
            obj.receiveShadow = true;
            const hasVertexColors = Boolean(obj.geometry.attributes.color);
            const mats = Array.isArray(obj.material)
              ? obj.material
              : [obj.material];
            for (const mat of mats) {
              if (mat instanceof THREE.MeshStandardMaterial) {
                mat.side = THREE.DoubleSide;
                mat.wireframe = wireframeRef.current;
                if (nm.includes("water")) {
                  mat.roughness = 0.16;
                  mat.metalness = 0.25;
                }
                const mname = (mat.name || "").toLowerCase();
                if (
                  mname.includes("building_wall") ||
                  (nm.includes("building") && !mname.includes("roof"))
                ) {
                  wallMats.push(mat);
                }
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
        loadedModelKeyRef.current = expectedCtx;
        groundMeshesRef.current = cachedGround;
        buildingWallMatsRef.current = wallMats;

        const box = new THREE.Box3().setFromObject(gltf.scene);
        const center = box.getCenter(new THREE.Vector3());
        const size = box.getSize(new THREE.Vector3());
        const maxDim = Math.max(size.x, size.y, size.z, 250);
        modelBoundsRef.current = { center, maxDim, minY: box.min.y };

        // Apply the exact currently selected time-of-day sun angle, shadows, and night glow (never clobbering user's hour!)
        applyLighting(timeOfDayRef.current);

        setModelReadyForContext(true);
        setStreetMode(false);
        setFlythroughActive(false);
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
          loadedModelKeyRef.current = "";
          setModelReadyForContext(false);
          setStatus(`Failed to load 3D tile: ${String(err)}`);
        }
      }
    );

    return () => {
      cancelled = true;
    };
  }, [glbUrl, activeContextKey, applyLighting, cancelPendingInspection]);

  useEffect(() => {
    if (!currentModelRef.current) return;
    currentModelRef.current.traverse((obj) => {
      if (obj instanceof THREE.Mesh) {
        const mats = Array.isArray(obj.material)
          ? obj.material
          : [obj.material];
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
    setStreetMode(false);
    setFlythroughActive(false);
    const camera = cameraRef.current;
    const controls = controlsRef.current;
    if (!camera || !controls) return;
    const bounds = modelBoundsRef.current ?? {
      center: new THREE.Vector3(2000, 0, 2000),
      maxDim: 3200,
      minY: 0,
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

  const enterStreetDrivePreview = () => {
    setFlythroughActive(false);
    if (streetMode) {
      setCameraPreset("iso");
      return;
    }
    const camera = cameraRef.current;
    const model = currentModelRef.current;
    if (!camera || !model) return;
    const bounds = modelBoundsRef.current ?? {
      center: new THREE.Vector3(2000, 0, 2000),
      maxDim: 3200,
      minY: 0,
    };

    model.updateMatrixWorld(true);
    const rc = new THREE.Raycaster();
    const down = new THREE.Vector3(0, -1, 0);
    const v0 = new THREE.Vector3();
    const v1 = new THREE.Vector3();
    const v2 = new THREE.Vector3();
    const v3 = new THREE.Vector3();

    const isOpenRoadPoint = (x: number, z: number): number | null => {
      rc.set(new THREE.Vector3(x, bounds.center.y + 600, z), down);
      const hits = rc.intersectObject(model, true);
      if (hits.length === 0) return null;
      const topName = hits[0].object.name.toLowerCase();
      if (topName.includes("building")) return null;
      const roadOrGround = hits.find((h) => {
        const nm = h.object.name.toLowerCase();
        return nm.includes("road") || nm.includes("terrain");
      });
      return roadOrGround ? roadOrGround.point.y : null;
    };

    type Candidate = { x: number; z: number; yaw: number; distSq: number };
    const candidates: Candidate[] = [];
    model.traverse((obj) => {
      if (!(obj instanceof THREE.Mesh)) return;
      if (!obj.name.toLowerCase().includes("road")) return;
      const pos = obj.geometry?.attributes?.position;
      if (!pos || pos.count < 4) return;
      const quadCount = Math.floor(pos.count / 4);
      const quadStep = Math.max(1, Math.floor(quadCount / 900));
      for (let q = 0; q < quadCount; q += quadStep) {
        const base = q * 4;
        v0.fromBufferAttribute(pos, base).applyMatrix4(obj.matrixWorld);
        v1.fromBufferAttribute(pos, base + 1).applyMatrix4(obj.matrixWorld);
        v2.fromBufferAttribute(pos, base + 2).applyMatrix4(obj.matrixWorld);
        v3.fromBufferAttribute(pos, base + 3).applyMatrix4(obj.matrixWorld);
        const ax = (v0.x + v1.x) * 0.5;
        const az = (v0.z + v1.z) * 0.5;
        const bx = (v2.x + v3.x) * 0.5;
        const bz = (v2.z + v3.z) * 0.5;
        const cx = (ax + bx) * 0.5;
        const cz = (az + bz) * 0.5;
        const ex = bx - ax;
        const ez = bz - az;
        if (ex * ex + ez * ez < 1.0) continue;
        const dx = cx - bounds.center.x;
        const dz = cz - bounds.center.z;
        candidates.push({
          x: cx,
          z: cz,
          yaw: Math.atan2(-ex, -ez),
          distSq: dx * dx + dz * dz,
        });
      }
    });
    candidates.sort((a, b) => a.distSq - b.distSq);

    let spawnX = bounds.center.x;
    let spawnZ = bounds.center.z;
    let spawnY = bounds.minY + 3.2;
    let spawnYaw = 0;
    let snapped = false;

    for (let i = 0; i < Math.min(candidates.length, 40); i++) {
      const c = candidates[i];
      const groundY = isOpenRoadPoint(c.x, c.z);
      if (groundY !== null) {
        spawnX = c.x;
        spawnZ = c.z;
        spawnY = groundY + 3.2;
        spawnYaw = c.yaw;
        snapped = true;
        break;
      }
    }

    if (!snapped) {
      for (let r = 0; r <= 180; r += 15) {
        for (let k = 0; k < 8; k++) {
          const ang = (k / 8) * Math.PI * 2;
          const tx = bounds.center.x + Math.cos(ang) * r;
          const tz = bounds.center.z + Math.sin(ang) * r;
          const groundY = isOpenRoadPoint(tx, tz);
          if (groundY !== null) {
            spawnX = tx;
            spawnZ = tz;
            spawnY = groundY + 3.2;
            snapped = true;
            break;
          }
        }
        if (snapped) break;
      }
    }

    camera.position.set(spawnX, spawnY, spawnZ);
    streetAnglesRef.current.yaw = spawnYaw;
    streetAnglesRef.current.pitch = 0.04;
    setStreetMode(true);
  };

  const toggleFlythrough = () => {
    if (flythroughActive) {
      setFlythroughActive(false);
      setFlythroughPaused(false);
      setCameraPreset("iso");
      return;
    }
    if (!modelReadyForContext || route3dPoints.length < 2 || !routeCurveRef.current)
      return;
    setStreetMode(false);
    setFlythroughPaused(false);
    flyProgressRef.current = 0;
    setFlythroughProgress(0);
    setFlythroughActive(true);
  };

  const cycleAtmosphere = () => {
    setTimeOfDay((h) =>
      h >= 9 && h < 16 ? 17.8 : h >= 16 && h < 19.5 ? 21.5 : 13.5
    );
  };

  const atmosphereLabel =
    timeOfDay >= 19.5 || timeOfDay < 5.5
      ? "Night"
      : timeOfDay >= 16.5 || timeOfDay < 8.0
        ? "Golden Hour"
        : "Daylight";

  return (
    <div className="viewport">
      <div
        className="viewport-controls"
        role="toolbar"
        aria-label="3D Viewport controls"
        style={{
          maxWidth: "min(760px, calc(100vw - 640px))",
          flexWrap: "wrap",
          justifyContent: "center",
          rowGap: 4,
        }}
      >
        {tiles.length > 1 && (
          <>
            <select
              className="ctrl-select"
              aria-label="Active sector"
              value={activeTile}
              onChange={(e) => onSelectTile(e.target.value)}
            >
              <option value={ALL_SECTORS_TILE_ID}>All Sectors</option>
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
        <button
          type="button"
          aria-pressed={streetMode}
          className={`ctrl-btn ${streetMode ? "active" : ""}`}
          onClick={enterStreetDrivePreview}
          disabled={!glbUrl || !modelReadyForContext}
          title="First-person street-level cab drive preview (WASD + mouse drag)"
        >
          <Car size={14} />
          Street View
        </button>
        {route3dPoints.length >= 2 && (
          <button
            type="button"
            aria-pressed={flythroughActive}
            className={`ctrl-btn ${flythroughActive ? "active" : ""}`}
            onClick={toggleFlythrough}
            disabled={!glbUrl || !modelReadyForContext}
            title={
              route3dSource === "route"
                ? "Automated 3D camera flythrough along your planned route"
                : "Automated 3D camera tour along the primary avenue"
            }
          >
            <PathIcon size={14} />
            Fly Route
          </button>
        )}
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
          aria-pressed={atmosphereLabel !== "Night"}
          className={`ctrl-btn ${atmosphereLabel !== "Night" ? "active" : ""}`}
          onClick={cycleAtmosphere}
          title="Cycle presets: Daylight · Golden Hour · Night (or drag 24h slider)"
        >
          <SunHorizon size={14} />
          {atmosphereLabel}
        </button>
        <label
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            padding: "0 6px",
            fontSize: 11,
            color: "var(--text-secondary)",
          }}
          title="Continuous 24-hour sun angle & night building window glow"
        >
          <input
            type="range"
            aria-label="Time of day"
            min={0}
            max={23.75}
            step={0.25}
            value={timeOfDay}
            onChange={(e) => setTimeOfDay(Number(e.target.value))}
            style={{ width: 58, accentColor: "var(--accent)", cursor: "pointer" }}
          />
          <span className="mono" style={{ minWidth: 36 }}>
            {formatHourLabel(timeOfDay)}
          </span>
        </label>
      </div>

      {streetMode && glbUrl && (
        <div
          style={{
            position: "absolute",
            top: 96,
            left: "50%",
            transform: "translateX(-50%)",
            zIndex: 12,
            padding: "6px 12px",
            borderRadius: 999,
            background: "rgba(9, 15, 24, 0.82)",
            border: "1px solid rgba(45, 212, 191, 0.45)",
            color: "#e2f1f4",
            fontSize: 12,
            backdropFilter: "blur(8px)",
            pointerEvents: "none",
          }}
        >
          Street View Cab · WASD / Arrows to cruise · Drag to look · Shift boost
          · Q/E height · Esc exit
        </div>
      )}

      {flythroughActive && glbUrl && (
        <div
          style={{
            position: "absolute",
            top: 96,
            left: "50%",
            transform: "translateX(-50%)",
            zIndex: 12,
            display: "inline-flex",
            alignItems: "center",
            gap: 10,
            padding: "6px 14px",
            borderRadius: 999,
            background: "rgba(9, 15, 24, 0.86)",
            border: "1px solid rgba(45, 212, 191, 0.45)",
            color: "#e2f1f4",
            fontSize: 12,
            backdropFilter: "blur(10px)",
          }}
        >
          <button
            type="button"
            className="ctrl-btn"
            onClick={() => setFlythroughPaused((p) => !p)}
            aria-label={flythroughPaused ? "Resume flythrough" : "Pause flythrough"}
            style={{ padding: "2px 8px" }}
          >
            {flythroughPaused ? (
              <Play size={12} weight="fill" />
            ) : (
              <Pause size={12} weight="fill" />
            )}
          </button>
          <span>
            {route3dSource === "route" ? "3D Route Flythrough" : "3D Avenue Tour"}
          </span>
          <input
            type="range"
            aria-label="Flythrough progress"
            min={0}
            max={1}
            step={0.005}
            value={flythroughProgress}
            onChange={(e) => {
              const v = Number(e.target.value);
              flyProgressRef.current = v;
              setFlythroughProgress(v);
            }}
            style={{ width: 130, accentColor: "var(--accent)" }}
          />
          <span className="mono">{Math.round(flythroughProgress * 100)}%</span>
          <button
            type="button"
            className="hud-close-btn"
            onClick={toggleFlythrough}
            aria-label="Exit flythrough"
          >
            <X size={12} />
          </button>
        </div>
      )}

      {(inspectedPoint || inspectLoading) && glbUrl && (
        <div
          role="region"
          aria-label="OSM Building Inspector"
          style={{
            position: "absolute",
            bottom: 66,
            left: "50%",
            transform: "translateX(-50%)",
            zIndex: 14,
            width: 310,
            padding: "12px 14px",
            borderRadius: 12,
            background: "rgba(10, 16, 26, 0.88)",
            border: "1px solid rgba(45, 212, 191, 0.35)",
            color: "#e6f2f6",
            fontSize: 12,
            backdropFilter: "blur(12px)",
            boxShadow: "0 12px 32px rgba(0,0,0,0.45)",
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              marginBottom: 6,
            }}
          >
            <div style={{ display: "inline-flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
              <Buildings size={14} style={{ color: "var(--accent)" }} />
              <span>
                {inspectLoading
                  ? "Inspecting OSM feature..."
                  : inspectedPoint?.building?.name ||
                    (inspectedPoint?.building
                      ? `${inspectedPoint.building.use_kind} structure`
                      : inspectedPoint?.nearest_road?.name || "OSM Street")}
              </span>
            </div>
            <button
              type="button"
              className="hud-close-btn"
              onClick={cancelPendingInspection}
              aria-label="Close OSM inspector"
            >
              <X size={12} />
            </button>
          </div>
          {inspectedPoint?.building && (
            <div style={{ display: "grid", gap: 3, marginBottom: inspectedPoint.nearest_road ? 8 : 0 }}>
              {inspectedPoint.building.address && (
                <div style={{ color: "#93c5fd" }}>{inspectedPoint.building.address}</div>
              )}
              <div style={{ color: "#94a3b8" }}>
                Type: <strong style={{ color: "#e2e8f0" }}>{inspectedPoint.building.use_kind}</strong>
                {inspectedPoint.building.landmark ? " · Landmark" : ""}
              </div>
              <div style={{ color: "#94a3b8" }}>
                Height: <strong style={{ color: "#e2e8f0" }}>{inspectedPoint.building.height_m.toFixed(1)} m</strong>{" "}
                (~{inspectedPoint.building.floors} fl) · Roof:{" "}
                <strong style={{ color: "#e2e8f0" }}>{inspectedPoint.building.roof_shape}</strong>
              </div>
              {inspectedPoint.building.material && (
                <div style={{ color: "#94a3b8" }}>
                  Facade: <strong style={{ color: "#e2e8f0" }}>{inspectedPoint.building.material}</strong>
                </div>
              )}
            </div>
          )}
          {inspectedPoint?.nearest_road && (
            <div
              style={{
                borderTop: inspectedPoint.building
                  ? "1px solid rgba(148, 163, 184, 0.2)"
                  : "none",
                paddingTop: inspectedPoint.building ? 6 : 0,
                color: "#94a3b8",
              }}
            >
              Road:{" "}
              <strong style={{ color: "#e2e8f0" }}>
                {inspectedPoint.nearest_road.name ||
                  inspectedPoint.nearest_road.route_ref ||
                  inspectedPoint.nearest_road.road_class}
              </strong>{" "}
              ({inspectedPoint.nearest_road.lanes}L · {inspectedPoint.nearest_road.speed_kph} km/h
              {inspectedPoint.nearest_road.bridge_structure
                ? ` · ${inspectedPoint.nearest_road.bridge_structure} bridge`
                : ""}
              )
            </div>
          )}
          {inspectedPoint?.lat != null && inspectedPoint?.lon != null && (
            <div className="mono" style={{ marginTop: 6, fontSize: 10.5, color: "#64748b" }}>
              {inspectedPoint.lat.toFixed(5)}, {inspectedPoint.lon.toFixed(5)} · {inspectedPoint.tile_id}
            </div>
          )}
        </div>
      )}

      {glbUrl && (
        <div
          className="viewport-layers-bar"
          role="toolbar"
          aria-label="Layer visibility"
        >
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
