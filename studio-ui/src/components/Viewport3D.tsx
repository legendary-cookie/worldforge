import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import {
  ArrowsClockwise,
  Car,
  Cube,
  GridFour,
  Hammer,
  MapTrifold,
  Polygon,
  SunHorizon,
} from "@phosphor-icons/react";

export const ALL_SECTORS_TILE_ID = "__all__";

export type LayerKey = "terrain" | "roads" | "buildings" | "water" | "rails";
type AtmosphereMode = "observatory" | "daylight" | "golden";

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
              try { img.close(); } catch {}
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
      if (name === opt.key || name.startsWith(`${opt.key}_`) || name.startsWith(`${opt.key}-`)) {
        obj.visible = visibility[opt.key];
        break;
      }
    }
  });
}

function createSkyDome(): { mesh: THREE.Mesh; uniforms: Record<string, THREE.IUniform> } {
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
  const [atmosphere, setAtmosphere] = useState<AtmosphereMode>("daylight");
  const [streetMode, setStreetMode] = useState(false);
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
  const skyRef = useRef<{ mesh: THREE.Mesh; uniforms: Record<string, THREE.IUniform> } | null>(null);
  const hemiLightRef = useRef<THREE.HemisphereLight | null>(null);
  const keyLightRef = useRef<THREE.DirectionalLight | null>(null);
  const rimLightRef = useRef<THREE.DirectionalLight | null>(null);
  const currentModelRef = useRef<THREE.Object3D | null>(null);
  const groundMeshesRef = useRef<THREE.Mesh[]>([]);
  const modelBoundsRef = useRef<{ center: THREE.Vector3; maxDim: number; minY: number } | null>(
    null
  );
  const wireframeRef = useRef(wireframe);
  wireframeRef.current = wireframe;
  const layerVisibleRef = useRef(layerVisible);
  layerVisibleRef.current = layerVisible;
  const streetModeRef = useRef(streetMode);
  streetModeRef.current = streetMode;
  const keysHeldRef = useRef<Set<string>>(new Set());
  const streetAnglesRef = useRef<{ yaw: number; pitch: number; dragging: boolean; lastX: number; lastY: number }>({
    yaw: 0,
    pitch: -0.04,
    dragging: false,
    lastX: 0,
    lastY: 0,
  });

  // Persistent WebGLRenderer (with soft PCF sun shadows & procedural Sky Dome), Scene, Camera, OrbitControls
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
    let lastTs = performance.now();
    let rafId = 0;

    const animate = (now: number) => {
      rafId = requestAnimationFrame(animate);
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;

      if (streetModeRef.current) {
        const st = streetAnglesRef.current;
        const speed = keysHeldRef.current.has("ShiftLeft") || keysHeldRef.current.has("ShiftRight") ? 95 : 28;
        const euler = new THREE.Euler(st.pitch, st.yaw, 0, "YXZ");
        camera.quaternion.setFromEuler(euler);
        forwardVec.set(0, 0, -1).applyEuler(new THREE.Euler(0, st.yaw, 0, "YXZ"));
        rightVec.set(1, 0, 0).applyEuler(new THREE.Euler(0, st.yaw, 0, "YXZ"));

        const held = keysHeldRef.current;
        if (held.has("KeyW") || held.has("ArrowUp")) camera.position.addScaledVector(forwardVec, speed * dt);
        if (held.has("KeyS") || held.has("ArrowDown")) camera.position.addScaledVector(forwardVec, -speed * dt);
        if (held.has("KeyD") || held.has("ArrowRight")) camera.position.addScaledVector(rightVec, speed * dt);
        if (held.has("KeyA") || held.has("ArrowLeft")) camera.position.addScaledVector(rightVec, -speed * dt);
        if (held.has("KeyE")) camera.position.y += 18 * dt;
        if (held.has("KeyQ")) camera.position.y = Math.max((modelBoundsRef.current?.minY ?? 0) + 1.8, camera.position.y - 18 * dt);

        // Keep ground-following cab height (~2.8m above surface) using cached ground meshes only
        // and continuous elevation selection (never snapping up onto overhead bridges/overpasses!)
        if (groundMeshesRef.current.length > 0 && !held.has("KeyE") && !held.has("KeyQ")) {
          const curGroundY = camera.position.y - 2.8;
          raycaster.set(new THREE.Vector3(camera.position.x, curGroundY + 12, camera.position.z), downDir);
          const hits = raycaster.intersectObjects(groundMeshesRef.current, false);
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
            camera.position.y += (targetY - camera.position.y) * Math.min(1, dt * 8);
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
      if (!streetModeRef.current) return;
      if (e.code === "Escape") {
        setStreetMode(false);
        return;
      }
      if (["KeyW", "KeyA", "KeyS", "KeyD", "KeyQ", "KeyE", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "ShiftLeft", "ShiftRight"].includes(e.code)) {
        keysHeldRef.current.add(e.code);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      keysHeldRef.current.delete(e.code);
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!streetModeRef.current) return;
      streetAnglesRef.current.dragging = true;
      streetAnglesRef.current.lastX = e.clientX;
      streetAnglesRef.current.lastY = e.clientY;
    };
    const onPointerMove = (e: PointerEvent) => {
      if (!streetModeRef.current || !streetAnglesRef.current.dragging) return;
      const dx = e.clientX - streetAnglesRef.current.lastX;
      const dy = e.clientY - streetAnglesRef.current.lastY;
      streetAnglesRef.current.lastX = e.clientX;
      streetAnglesRef.current.lastY = e.clientY;
      streetAnglesRef.current.yaw -= dx * 0.0042;
      streetAnglesRef.current.pitch = Math.max(-0.85, Math.min(0.85, streetAnglesRef.current.pitch - dy * 0.0038));
    };
    const onPointerUp = () => {
      streetAnglesRef.current.dragging = false;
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
      groundMeshesRef.current = [];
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

  // Sync OrbitControls enabled state with Street-Level Drive mode
  useEffect(() => {
    const controls = controlsRef.current;
    if (controls) {
      controls.enabled = !streetMode;
    }
    if (!streetMode) {
      keysHeldRef.current.clear();
    }
  }, [streetMode]);

  // Sync procedural sky dome, sun angle, fog & grid colors on theme or atmosphere toggle
  useEffect(() => {
    const scene = sceneRef.current;
    const hemi = hemiLightRef.current;
    const key = keyLightRef.current;
    const rim = rimLightRef.current;
    const sky = skyRef.current;
    if (!scene || !hemi || !key || !rim || !sky) return;

    const effective: AtmosphereMode = atmosphere;

    const center = modelBoundsRef.current?.center ?? new THREE.Vector3(2000, 0, 2000);
    if (effective === "golden") {
      scene.background = new THREE.Color("#f0b57d");
      scene.fog = new THREE.FogExp2("#dfa678", 0.000075);
      sky.uniforms.topColor.value.set("#284c7c");
      sky.uniforms.horizonColor.value.set("#f6b472");
      sky.uniforms.bottomColor.value.set("#4a3a32");
      sky.uniforms.sunDir.value.set(0.86, 0.24, 0.44).normalize();
      sky.uniforms.sunColor.value.set("#ffcf78");
      sky.uniforms.sunStrength.value = 1.05;
      hemi.color.set("#ffd9a8");
      hemi.groundColor.set("#3f3545");
      hemi.intensity = 0.95;
      key.color.set("#ffbe76");
      key.intensity = 2.15;
      key.position.set(center.x + 3400, center.y + 1050, center.z + 1700);
      key.target.position.copy(center);
      rim.color.set("#7aa7e8");
      rim.intensity = 0.45;
    } else if (effective === "daylight") {
      scene.background = new THREE.Color("#cde2f6");
      scene.fog = new THREE.FogExp2("#cfe0f0", 0.000052);
      sky.uniforms.topColor.value.set("#3678c4");
      sky.uniforms.horizonColor.value.set("#cde2f6");
      sky.uniforms.bottomColor.value.set("#7d93a8");
      sky.uniforms.sunDir.value.set(0.54, 0.74, 0.39).normalize();
      sky.uniforms.sunColor.value.set("#fff7e2");
      sky.uniforms.sunStrength.value = 0.85;
      hemi.color.set("#d8eeff");
      hemi.groundColor.set("#4a5562");
      hemi.intensity = 1.15;
      key.color.set("#fff6e8");
      key.intensity = 1.85;
      key.position.set(center.x + 2200, center.y + 3100, center.z + 1600);
      key.target.position.copy(center);
      rim.color.set("#9ec5e8");
      rim.intensity = 0.32;
    } else {
      scene.background = new THREE.Color("#070c14");
      scene.fog = new THREE.FogExp2("#08101c", 0.000085);
      sky.uniforms.topColor.value.set("#050912");
      sky.uniforms.horizonColor.value.set("#132438");
      sky.uniforms.bottomColor.value.set("#05080d");
      sky.uniforms.sunDir.value.set(-0.5, 0.65, -0.55).normalize();
      sky.uniforms.sunColor.value.set("#94d2ff");
      sky.uniforms.sunStrength.value = 0.32;
      hemi.color.set("#96c5f0");
      hemi.groundColor.set("#141e2b");
      hemi.intensity = 0.82;
      key.color.set("#dbeafe");
      key.intensity = 1.35;
      key.position.set(center.x + 2200, center.y + 3400, center.z + 1500);
      key.target.position.copy(center);
      rim.color.set("#2dd4bf");
      rim.intensity = 0.52;
    }

    const isBright = effective !== "observatory";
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
      nextGrid.position.set(center.x, (modelBoundsRef.current?.minY ?? 0) - 0.5, center.z);
      nextGrid.visible = showGrid;
      scene.add(nextGrid);
      gridRef.current = nextGrid;
    }
  }, [theme, atmosphere]);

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
    const key = keyLightRef.current;
    if (!scene || !camera || !controls) return;

    if (!glbUrl) {
      if (currentModelRef.current) {
        scene.remove(currentModelRef.current);
        disposeObject3D(currentModelRef.current);
        currentModelRef.current = null;
        modelBoundsRef.current = null;
      }
      groundMeshesRef.current = [];
      setStreetMode(false);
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

        const cachedGround: THREE.Mesh[] = [];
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
            const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
            for (const mat of mats) {
              if (mat instanceof THREE.MeshStandardMaterial) {
                mat.side = THREE.DoubleSide;
                mat.wireframe = wireframeRef.current;
                if (nm.includes("water")) {
                  mat.roughness = 0.16;
                  mat.metalness = 0.25;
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
        groundMeshesRef.current = cachedGround;

        const box = new THREE.Box3().setFromObject(gltf.scene);
        const center = box.getCenter(new THREE.Vector3());
        const size = box.getSize(new THREE.Vector3());
        const maxDim = Math.max(size.x, size.y, size.z, 250);
        modelBoundsRef.current = { center, maxDim, minY: box.min.y };

        // Fit directional sun shadow frustum cleanly around the loaded city footprint
        if (key) {
          const halfSpan = Math.min(Math.max(maxDim * 0.62, 600), 4200);
          key.shadow.camera.left = -halfSpan;
          key.shadow.camera.right = halfSpan;
          key.shadow.camera.top = halfSpan;
          key.shadow.camera.bottom = -halfSpan;
          key.shadow.camera.updateProjectionMatrix();
          key.position.set(center.x + halfSpan * 0.85, center.y + halfSpan * 1.15, center.z + halfSpan * 0.62);
          key.target.position.copy(center);
          key.target.updateMatrixWorld();
        }

        setStreetMode(false);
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
    setStreetMode(false);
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

    // Snap cab spawn onto the nearest open road surface (never inside a building footprint!)
    // and orient yaw directly down the avenue!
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
      // wf-export-gltf emits 4 vertices per road quad: [a+n, a-n, b+n, b-n]
      // Computing cross-section midpoints places the cab on the exact centerline facing straight down the lane!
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
        candidates.push({ x: cx, z: cz, yaw: Math.atan2(-ex, -ez), distSq: dx * dx + dz * dz });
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
      // Spiral fallback around center for open ground clear of buildings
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

  const cycleAtmosphere = () => {
    setAtmosphere((prev) =>
      prev === "daylight" ? "golden" : prev === "golden" ? "observatory" : "daylight"
    );
  };

  const atmosphereLabel =
    atmosphere === "golden" ? "Golden Hour" : atmosphere === "daylight" ? "Daylight" : "Night";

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
          className={`ctrl-btn ${!streetMode ? "" : ""}`}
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
          disabled={!glbUrl}
          title="First-person street-level cab drive preview (WASD + mouse drag)"
        >
          <Car size={14} />
          Street View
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
          aria-pressed={atmosphere !== "observatory"}
          className={`ctrl-btn ${atmosphere !== "observatory" ? "active" : ""}`}
          onClick={cycleAtmosphere}
          title="Cycle lighting atmosphere: Daylight · Golden Hour · Night"
        >
          <SunHorizon size={14} />
          {atmosphereLabel}
        </button>
      </div>

      {streetMode && glbUrl && (
        <div
          style={{
            position: "absolute",
            top: 58,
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
          Street View Cab · WASD / Arrows to cruise · Drag to look · Shift boost · Q/E height · Esc exit
        </div>
      )}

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
