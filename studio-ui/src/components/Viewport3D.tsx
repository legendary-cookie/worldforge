import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";

interface Viewport3DProps {
  glbUrl: string | null;
}

export default function Viewport3D({ glbUrl }: Viewport3DProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [status, setStatus] = useState<string>("");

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
    scene.background = new THREE.Color("#0b0f17");

    const camera = new THREE.PerspectiveCamera(50, width / height, 1, 50000);
    camera.position.set(1600, 1200, 2400);

    renderer.setSize(width, height);
    host.innerHTML = "";
    host.appendChild(renderer.domElement);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.target.set(1000, 0, 1000);
    controls.update();

    scene.add(new THREE.AmbientLight(0xffffff, 0.8));
    const dir = new THREE.DirectionalLight(0xffffff, 1.2);
    dir.position.set(2000, 3500, 1500);
    scene.add(dir);

    const grid = new THREE.GridHelper(4000, 20, 0x334155, 0x1e293b);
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
              }
            }
          });
          scene.add(gltf.scene);

          const box = new THREE.Box3().setFromObject(gltf.scene);
          const center = box.getCenter(new THREE.Vector3());
          const size = box.getSize(new THREE.Vector3());
          const maxDim = Math.max(size.x, size.y, size.z, 200);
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
    };
  }, [glbUrl]);

  return (
    <div className="viewport">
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
            color: "#94a3b8",
            fontSize: 14,
          }}
        >
          {status || 'Click "Build World IR" to generate and preview a 3D tile'}
        </div>
      )}
    </div>
  );
}
