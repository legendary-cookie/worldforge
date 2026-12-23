import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";

interface Viewport3DProps {
  glbUrl: string | null;
  tiles: string[];
  activeTile: string;
  onSelectTile: (tileId: string) => void;
}

export default function Viewport3D({
  glbUrl,
  tiles,
  activeTile,
  onSelectTile,
}: Viewport3DProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [status, setStatus] = useState<string>("");
  const [wireframe, setWireframe] = useState(false);
  const sceneRef = useRef<THREE.Scene | null>(null);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    let renderer: THREE.WebGLRenderer;
    try {
      renderer = new THREE.WebGLRenderer({ antialias: true });
    } catch (err) {
      setStatus(`WebGL unavailable: ${String(err)}`);
      return;
    }

    const width = Math.max(host.clientWidth, 1);
    const height = Math.max(host.clientHeight, 1);

    const scene = new THREE.Scene();
    scene.background = new THREE.Color("#0e1211");
    sceneRef.current = scene;

    const camera = new THREE.PerspectiveCamera(50, width / height, 1, 50000);
    camera.position.set(1600, 1200, 2400);

    renderer.setSize(width, height);
    host.innerHTML = "";
    host.appendChild(renderer.domElement);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.target.set(1000, 0, 1000);
    controls.update();

    scene.add(new THREE.AmbientLight(0xffffff, 0.85));
    const dir = new THREE.DirectionalLight(0xfff5e4, 1.25);
    dir.position.set(2200, 3600, 1400);
    scene.add(dir);

    const grid = new THREE.GridHelper(4000, 20, 0x28332f, 0x1c2421);
    grid.position.set(2000, 0, 2000);
    scene.add(grid);

    if (glbUrl) {
      setStatus("Loading 3D tile...");
      const loader = new GLTFLoader();
      loader.load(
        glbUrl,
        (gltf) => {
          gltf.scene.traverse((obj) => {
            if (obj instanceof THREE.Mesh) {
              if (!obj.geometry.attributes.normal) {
                obj.geometry.computeVertexNormals();
              }
              if (obj.material instanceof THREE.MeshStandardMaterial) {
                obj.material.side = THREE.DoubleSide;
                obj.material.wireframe = wireframe;
              }
            }
          });
          scene.add(gltf.scene);

          const box = new THREE.Box3().setFromObject(gltf.scene);
          const center = box.getCenter(new THREE.Vector3());
          const size = box.getSize(new THREE.Vector3());
          const maxDim = Math.max(size.x, size.y, size.z, 250);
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
          setStatus(`Failed to load 3D tile: ${String(err)}`);
        }
      );
    } else {
      setStatus("");
    }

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
      controls.dispose();
      renderer.dispose();
      sceneRef.current = null;
    };
  }, [glbUrl]);

  useEffect(() => {
    if (!sceneRef.current) return;
    sceneRef.current.traverse((obj) => {
      if (obj instanceof THREE.Mesh && obj.material instanceof THREE.MeshStandardMaterial) {
        obj.material.wireframe = wireframe;
      }
    });
  }, [wireframe]);

  return (
    <div className="viewport">
      <div className="viewport-controls">
        {tiles.length > 1 && (
          <select
            value={activeTile}
            onChange={(e) => onSelectTile(e.target.value)}
            style={{ fontSize: 12, padding: "4px 8px" }}
          >
            {tiles.map((t) => (
              <option key={t} value={t}>
                Sector {t}
              </option>
            ))}
          </select>
        )}
        <button
          className={`tab-btn ${wireframe ? "active" : ""}`}
          onClick={() => setWireframe((w) => !w)}
        >
          Wireframe
        </button>
      </div>
      <div ref={hostRef} style={{ width: "100%", height: "100%" }} />
      {(!glbUrl || status) && (
        <div
          style={{
            position: "absolute",
            inset: 0,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            pointerEvents: "none",
            color: "#8f9d96",
            fontSize: 14,
          }}
        >
          {status || 'Select any continent, country, region, or city and click "Build World"'}
        </div>
      )}
    </div>
  );
}
