import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import type { Domain, Edge, GraphNode } from "../../api/types";
import type { LayoutMsg } from "./layout.worker";

export type SceneCallbacks = {
  onHover(id: string | null): void;
  onSelect(id: string | null): void;
  onOpen(id: string): void;
  onStats(stats: { fps: number; settling: boolean }): void;
};

const BG = new THREE.Color("#0E1430");
/** Positions survive view switches and edits so the web never reshuffles. */
const positionCache = new Map<string, [number, number, number]>();
const reducedMotion = typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;

const PICK_VERT = /* glsl */ `
attribute vec3 pickColor;
varying vec3 vPick;
void main() {
  vPick = pickColor;
  gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(position, 1.0);
}`;
const PICK_FRAG = /* glsl */ `
varying vec3 vPick;
void main() { gl_FragColor = vec4(vPick, 1.0); }`;

const ease = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2);

export class GraphScene {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private pickScene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private controls: OrbitControls;
  private pickTarget = new THREE.WebGLRenderTarget(1, 1);
  private pickPixel = new Uint8Array(4);
  private geometry = new THREE.IcosahedronGeometry(1, 2);
  private material = new THREE.MeshStandardMaterial({ roughness: 0.38, metalness: 0.08 });
  private pickMaterial = new THREE.ShaderMaterial({ vertexShader: PICK_VERT, fragmentShader: PICK_FRAG, toneMapped: false });
  private mesh: THREE.InstancedMesh | null = null;
  private pickMesh: THREE.InstancedMesh | null = null;
  private lines: THREE.LineSegments | null = null;
  private hiLines: THREE.LineSegments;
  private halo: THREE.Mesh;
  private hoverHalo: THREE.Mesh;
  private worker: Worker;
  private raf = 0;
  private ro: ResizeObserver;

  private ids: string[] = [];
  private index = new Map<string, number>();
  private nodes: GraphNode[] = [];
  private edgePairs = new Int32Array(0);
  private edgeIds: string[] = [];
  private adjacency: number[][] = [];
  private pos = new Float32Array(0);
  private target = new Float32Array(0);
  private size = new Float32Array(0);
  private baseColor: THREE.Color[] = [];
  private domainIdx = new Int32Array(0);
  private domains: Domain[] = [];
  private rank: number[] = [];
  private settling = false;
  private layoutDirty = true;
  private fitted = false;
  private framesSinceData = 0;

  private selected = -1;
  private hovered = -1;
  private pointer = new THREE.Vector2();
  private pointerInside = false;
  private pointerMoved = false;
  private downAt: { x: number; y: number; t: number } | null = null;
  private fly: { from: THREE.Vector3; to: THREE.Vector3; tFrom: THREE.Vector3; tTo: THREE.Vector3; start: number; dur: number } | null = null;

  private labelLayer: HTMLDivElement;
  private labelPool: HTMLDivElement[] = [];
  private clusterLabels: HTMLDivElement[] = [];
  private frames = 0;
  private lastStats = performance.now();

  constructor(
    private container: HTMLElement,
    private cb: SceneCallbacks,
  ) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, powerPreference: "high-performance" });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    this.renderer.setClearColor(0x000000, 0);
    this.renderer.domElement.className = "web-canvas";
    container.appendChild(this.renderer.domElement);

    this.labelLayer = document.createElement("div");
    this.labelLayer.className = "web-labels";
    this.labelLayer.setAttribute("aria-hidden", "true");
    container.appendChild(this.labelLayer);

    this.camera = new THREE.PerspectiveCamera(48, 1, 1, 12000);
    this.camera.position.set(0, 140, 620);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.08;
    this.controls.rotateSpeed = 0.6;
    this.controls.zoomSpeed = 0.9;
    this.controls.minDistance = 20;
    this.controls.maxDistance = 4000;

    this.scene.fog = new THREE.FogExp2(BG, 0.0009);
    this.scene.add(new THREE.HemisphereLight(0xe4e9ff, 0x1a2350, 2.1));
    const key = new THREE.DirectionalLight(0xffffff, 1.4);
    key.position.set(300, 500, 400);
    this.scene.add(key);

    this.hiLines = new THREE.LineSegments(
      new THREE.BufferGeometry(),
      new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.95, depthWrite: false }),
    );
    this.hiLines.frustumCulled = false;
    this.scene.add(this.hiLines);

    const ringGeo = new THREE.RingGeometry(1.45, 1.7, 48);
    this.halo = new THREE.Mesh(ringGeo, new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0.95, side: THREE.DoubleSide, depthTest: false }));
    this.hoverHalo = new THREE.Mesh(ringGeo, new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0.45, side: THREE.DoubleSide, depthTest: false }));
    this.halo.renderOrder = this.hoverHalo.renderOrder = 10;
    this.halo.visible = this.hoverHalo.visible = false;
    this.scene.add(this.halo, this.hoverHalo);

    this.worker = new Worker(new URL("./layout.worker.ts", import.meta.url), { type: "module" });
    this.worker.onmessage = (ev: MessageEvent<{ type: string; positions: Float32Array<ArrayBuffer>; alpha: number }>) => {
      if (ev.data.type !== "positions" || ev.data.positions.length !== this.target.length) return;
      this.target = ev.data.positions;
      this.settling = ev.data.alpha > 0.004;
      this.layoutDirty = true;
    };

    const el = this.renderer.domElement;
    el.addEventListener("pointermove", this.onPointerMove);
    el.addEventListener("pointerdown", this.onPointerDown);
    el.addEventListener("pointerup", this.onPointerUp);
    el.addEventListener("pointerleave", this.onPointerLeave);
    el.addEventListener("dblclick", this.onDblClick);

    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(container);
    this.resize();
    this.raf = requestAnimationFrame(this.frame);
  }

  // ── Data ────────────────────────────────────────────────────────────────
  setData(nodes: GraphNode[], edges: Edge[], domains: Domain[]) {
    // Save current positions before rebuilding.
    for (let i = 0; i < this.ids.length; i++) positionCache.set(this.ids[i], [this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]]);
    const selectedId = this.selected >= 0 ? this.ids[this.selected] : null;

    this.nodes = nodes;
    this.domains = domains;
    this.ids = nodes.map((n) => n.id);
    this.index = new Map(this.ids.map((id, i) => [id, i]));
    const count = nodes.length;
    const domIds = domains.map((d) => d.id);
    this.domainIdx = Int32Array.from(nodes.map((n) => Math.max(0, domIds.indexOf(n.domain_id))));

    const pairs: number[] = [];
    const weights: number[] = [];
    const cross: number[] = [];
    this.edgeIds = [];
    this.adjacency = Array.from({ length: count }, () => []);
    for (const e of edges) {
      const a = this.index.get(e.from_node_id);
      const b = this.index.get(e.to_node_id);
      if (a === undefined || b === undefined || a === b) continue;
      pairs.push(a, b);
      weights.push(e.weight);
      cross.push(this.domainIdx[a] !== this.domainIdx[b] ? 1 : 0);
      this.edgeIds.push(e.id);
      this.adjacency[a].push(b);
      this.adjacency[b].push(a);
    }
    this.edgePairs = Int32Array.from(pairs);
    this.size = Float32Array.from(nodes.map((n, i) => {
      const deg = this.adjacency[i].length;
      const hub = n.kind === "subject" || n.kind === "project" || n.kind === "person" && n.title === "You" ? 1.6 : 0;
      return 2.2 + Math.sqrt(deg) * 1.15 + hub;
    }));
    this.rank = [...this.ids.keys()].sort((a, b) => this.size[b] - this.size[a]);

    // Domain anchors on a ring, sized to the graph.
    const R = 170 + Math.sqrt(count) * 5;
    const anchors = new Float32Array(Math.max(1, domains.length) * 3);
    domains.forEach((_, d) => {
      const a = (d / Math.max(1, domains.length)) * Math.PI * 2 - Math.PI / 2;
      anchors[d * 3] = Math.cos(a) * R;
      anchors[d * 3 + 1] = (d % 2 ? 1 : -1) * R * 0.12;
      anchors[d * 3 + 2] = Math.sin(a) * R * 0.75;
    });

    this.pos = new Float32Array(count * 3);
    const initial = new Float32Array(count * 3).fill(NaN);
    for (let i = 0; i < count; i++) {
      const c = positionCache.get(this.ids[i]);
      if (c) {
        initial.set(c, i * 3);
        this.pos.set(c, i * 3);
      } else {
        const d = this.domainIdx[i];
        // New nodes appear next to a neighbour if they have one.
        const nb = this.adjacency[i].find((j) => positionCache.has(this.ids[j]));
        const p = nb !== undefined ? positionCache.get(this.ids[nb])! : [anchors[d * 3], anchors[d * 3 + 1], anchors[d * 3 + 2]];
        this.pos.set([p[0] + Math.random() * 8 - 4, p[1] + Math.random() * 8 - 4, p[2] + Math.random() * 8 - 4], i * 3);
        if (nb !== undefined) initial.set(this.pos.subarray(i * 3, i * 3 + 3), i * 3);
      }
    }
    this.target = this.pos.slice();
    this.fitted = this.fitted && count > 0 && positionCache.size > 0;
    this.framesSinceData = 0;

    const msg: LayoutMsg = { type: "init", count, domainIndex: this.domainIdx, anchors, links: this.edgePairs, weights: Float32Array.from(weights), cross: Uint8Array.from(cross), initial };
    this.worker.postMessage(msg);
    this.settling = true;

    this.buildMeshes();
    this.buildClusterLabels();
    this.selected = selectedId ? this.index.get(selectedId) ?? -1 : -1;
    this.hovered = -1;
    this.refreshColors();
    this.refreshHighlight();
    this.layoutDirty = true;
  }

  private buildMeshes() {
    const count = this.ids.length;
    for (const o of [this.mesh, this.pickMesh, this.lines]) {
      if (!o) continue;
      o.parent?.remove(o);
      if (o instanceof THREE.LineSegments) o.geometry.dispose();
      if (o instanceof THREE.InstancedMesh) o.dispose();
    }
    this.mesh = new THREE.InstancedMesh(this.geometry, this.material, Math.max(1, count));
    this.mesh.count = count;
    this.mesh.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
    this.mesh.frustumCulled = false;
    this.mesh.instanceColor = new THREE.InstancedBufferAttribute(new Float32Array(Math.max(1, count) * 3), 3);
    this.scene.add(this.mesh);

    this.pickMesh = new THREE.InstancedMesh(this.geometry.clone(), this.pickMaterial, Math.max(1, count));
    this.pickMesh.count = count;
    this.pickMesh.instanceMatrix = this.mesh.instanceMatrix;
    this.pickMesh.frustumCulled = false;
    const pc = new Float32Array(Math.max(1, count) * 3);
    for (let i = 0; i < count; i++) {
      const id = i + 1;
      pc[i * 3] = ((id >> 16) & 255) / 255;
      pc[i * 3 + 1] = ((id >> 8) & 255) / 255;
      pc[i * 3 + 2] = (id & 255) / 255;
    }
    this.pickMesh.geometry.setAttribute("pickColor", new THREE.InstancedBufferAttribute(pc, 3));
    this.pickScene.add(this.pickMesh);

    this.baseColor = this.nodes.map((n) => {
      const c = new THREE.Color(this.domains.find((d) => d.id === n.domain_id)?.color ?? "#9AA3C7");
      // Kinds vary in lightness so the clusters have texture without new hues.
      const shift = ({ subject: 0.06, project: 0.06, teacher: -0.04, grade: 0.02, email: -0.08, file: -0.1, note: -0.02, event: 0.03, profile_digest: 0.12, person: 0.08 } as Record<string, number>)[n.kind] ?? 0;
      return c.offsetHSL(0, 0, shift);
    });

    const segs = this.edgePairs.length / 2;
    const lg = new THREE.BufferGeometry();
    lg.setAttribute("position", new THREE.BufferAttribute(new Float32Array(segs * 6), 3).setUsage(THREE.DynamicDrawUsage));
    const cols = new Float32Array(segs * 6);
    for (let s = 0; s < segs; s++) {
      const a = this.baseColor[this.edgePairs[s * 2]];
      const b = this.baseColor[this.edgePairs[s * 2 + 1]];
      cols.set([a.r, a.g, a.b, b.r, b.g, b.b], s * 6);
    }
    lg.setAttribute("color", new THREE.BufferAttribute(cols, 3));
    this.lines = new THREE.LineSegments(lg, new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: count > 3000 ? 0.12 : 0.26, depthWrite: false }));
    this.lines.frustumCulled = false;
    this.scene.add(this.lines);
  }

  private buildClusterLabels() {
    for (const el of this.clusterLabels) el.remove();
    this.clusterLabels = this.domains.map((d) => {
      const el = document.createElement("div");
      el.className = "cluster-label";
      el.style.setProperty("--c", d.color);
      const count = this.nodes.filter((n) => n.domain_id === d.id).length;
      el.innerHTML = `<span class="cluster-name"></span><span class="cluster-count">${count.toLocaleString()}</span>`;
      (el.firstChild as HTMLElement).textContent = d.display_name;
      this.labelLayer.appendChild(el);
      return el;
    });
  }

  // ── Selection ──────────────────────────────────────────────────────────
  setSelected(id: string | null) {
    const i = id ? this.index.get(id) ?? -1 : -1;
    if (i === this.selected) return;
    this.selected = i;
    this.refreshColors();
    this.refreshHighlight();
  }

  focus(id: string) {
    const i = this.index.get(id);
    if (i === undefined) return;
    const p = new THREE.Vector3(this.target[i * 3], this.target[i * 3 + 1], this.target[i * 3 + 2]);
    const dir = this.camera.position.clone().sub(this.controls.target).normalize();
    const dist = 70 + this.size[i] * 10;
    this.flyTo(p.clone().add(dir.multiplyScalar(dist)), p);
  }

  fit() {
    const count = this.ids.length;
    if (!count) return;
    const box = new THREE.Box3();
    const v = new THREE.Vector3();
    for (let i = 0; i < count; i++) box.expandByPoint(v.set(this.target[i * 3], this.target[i * 3 + 1], this.target[i * 3 + 2]));
    const sphere = box.getBoundingSphere(new THREE.Sphere());
    const dist = (sphere.radius / Math.sin(THREE.MathUtils.degToRad(this.camera.fov / 2))) * 0.82;
    const dir = new THREE.Vector3(0.08, 0.32, 1).normalize();
    this.flyTo(sphere.center.clone().add(dir.multiplyScalar(Math.max(dist, 120))), sphere.center);
  }

  private flyTo(pos: THREE.Vector3, look: THREE.Vector3) {
    if (reducedMotion) {
      this.camera.position.copy(pos);
      this.controls.target.copy(look);
      return;
    }
    this.fly = { from: this.camera.position.clone(), to: pos, tFrom: this.controls.target.clone(), tTo: look, start: performance.now(), dur: 900 };
  }

  private refreshColors() {
    if (!this.mesh?.instanceColor) return;
    const arr = this.mesh.instanceColor.array as Float32Array;
    const nb = this.selected >= 0 ? new Set([this.selected, ...this.adjacency[this.selected]]) : null;
    const dim = new THREE.Color();
    for (let i = 0; i < this.ids.length; i++) {
      const c = this.baseColor[i];
      if (nb && !nb.has(i)) {
        dim.copy(c).lerp(BG, 0.78);
        arr.set([dim.r, dim.g, dim.b], i * 3);
      } else arr.set([c.r, c.g, c.b], i * 3);
    }
    this.mesh.instanceColor.needsUpdate = true;
    if (this.lines) (this.lines.material as THREE.LineBasicMaterial).opacity = nb ? 0.05 : this.ids.length > 3000 ? 0.12 : 0.26;
  }

  private refreshHighlight() {
    const g = this.hiLines.geometry;
    if (this.selected < 0) {
      g.setAttribute("position", new THREE.BufferAttribute(new Float32Array(0), 3));
      g.setAttribute("color", new THREE.BufferAttribute(new Float32Array(0), 3));
      return;
    }
    const nbs = this.adjacency[this.selected];
    const p = new Float32Array(nbs.length * 6);
    const c = new Float32Array(nbs.length * 6);
    const a = this.baseColor[this.selected];
    nbs.forEach((j, k) => {
      const b = this.baseColor[j];
      c.set([a.r, a.g, a.b, b.r, b.g, b.b], k * 6);
    });
    g.setAttribute("position", new THREE.BufferAttribute(p, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute("color", new THREE.BufferAttribute(c, 3));
    this.layoutDirty = true;
  }

  // ── Input ──────────────────────────────────────────────────────────────
  private onPointerMove = (e: PointerEvent) => {
    const r = this.renderer.domElement.getBoundingClientRect();
    this.pointer.set(e.clientX - r.left, e.clientY - r.top);
    this.pointerInside = true;
    this.pointerMoved = true;
  };
  private onPointerLeave = () => {
    this.pointerInside = false;
    this.setHovered(-1);
  };
  private onPointerDown = (e: PointerEvent) => {
    this.downAt = { x: e.clientX, y: e.clientY, t: performance.now() };
  };
  private onPointerUp = (e: PointerEvent) => {
    const d = this.downAt;
    this.downAt = null;
    if (!d || Math.hypot(e.clientX - d.x, e.clientY - d.y) > 5) return;
    const hit = this.pick();
    this.cb.onSelect(hit >= 0 ? this.ids[hit] : null);
  };
  private onDblClick = () => {
    const hit = this.pick();
    if (hit >= 0) this.cb.onOpen(this.ids[hit]);
  };

  private setHovered(i: number) {
    if (i === this.hovered) return;
    this.hovered = i;
    this.renderer.domElement.style.cursor = i >= 0 ? "pointer" : "";
    this.cb.onHover(i >= 0 ? this.ids[i] : null);
  }

  /** GPU picking: render instance IDs into a 1×1 target under the pointer. */
  private pick(): number {
    if (!this.pickMesh || !this.ids.length) return -1;
    const w = this.renderer.domElement.clientWidth;
    const h = this.renderer.domElement.clientHeight;
    const dpr = this.renderer.getPixelRatio();
    this.camera.setViewOffset(w, h, Math.floor(this.pointer.x), Math.floor(this.pointer.y), 1, 1);
    this.renderer.setRenderTarget(this.pickTarget);
    this.renderer.setClearColor(0x000000, 1);
    this.renderer.clear();
    this.renderer.render(this.pickScene, this.camera);
    this.renderer.setRenderTarget(null);
    this.renderer.setClearColor(0x000000, 0);
    this.camera.clearViewOffset();
    this.renderer.readRenderTargetPixels(this.pickTarget, 0, 0, 1, 1, this.pickPixel);
    void dpr;
    const id = (this.pickPixel[0] << 16) | (this.pickPixel[1] << 8) | this.pickPixel[2];
    return id > 0 && id <= this.ids.length ? id - 1 : -1;
  }

  // ── Frame loop ─────────────────────────────────────────────────────────
  private frame = (now: number) => {
    this.raf = requestAnimationFrame(this.frame);
    this.framesSinceData++;

    if (this.fly) {
      const t = Math.min(1, (now - this.fly.start) / this.fly.dur);
      const k = ease(t);
      this.camera.position.lerpVectors(this.fly.from, this.fly.to, k);
      this.controls.target.lerpVectors(this.fly.tFrom, this.fly.tTo, k);
      if (t >= 1) this.fly = null;
    }
    this.controls.update();

    const count = this.ids.length;
    if (this.layoutDirty && this.mesh) {
      let moving = false;
      const k = reducedMotion ? 1 : 0.22;
      for (let i = 0; i < count * 3; i++) {
        const d = this.target[i] - this.pos[i];
        if (d > 0.01 || d < -0.01) {
          this.pos[i] += d * k;
          moving = true;
        } else this.pos[i] = this.target[i];
      }
      const m = this.mesh.instanceMatrix.array as Float32Array;
      for (let i = 0; i < count; i++) {
        const s = this.size[i];
        const o = i * 16;
        m[o] = s; m[o + 1] = 0; m[o + 2] = 0; m[o + 3] = 0;
        m[o + 4] = 0; m[o + 5] = s; m[o + 6] = 0; m[o + 7] = 0;
        m[o + 8] = 0; m[o + 9] = 0; m[o + 10] = s; m[o + 11] = 0;
        m[o + 12] = this.pos[i * 3]; m[o + 13] = this.pos[i * 3 + 1]; m[o + 14] = this.pos[i * 3 + 2]; m[o + 15] = 1;
      }
      this.mesh.instanceMatrix.needsUpdate = true;
      if (this.lines) {
        const lp = this.lines.geometry.getAttribute("position") as THREE.BufferAttribute;
        const arr = lp.array as Float32Array;
        for (let s = 0; s < this.edgePairs.length / 2; s++) {
          const a = this.edgePairs[s * 2] * 3;
          const b = this.edgePairs[s * 2 + 1] * 3;
          arr[s * 6] = this.pos[a]; arr[s * 6 + 1] = this.pos[a + 1]; arr[s * 6 + 2] = this.pos[a + 2];
          arr[s * 6 + 3] = this.pos[b]; arr[s * 6 + 4] = this.pos[b + 1]; arr[s * 6 + 5] = this.pos[b + 2];
        }
        lp.needsUpdate = true;
      }
      if (this.selected >= 0) {
        const hp = this.hiLines.geometry.getAttribute("position") as THREE.BufferAttribute | undefined;
        if (hp) {
          const arr = hp.array as Float32Array;
          const a = this.selected * 3;
          this.adjacency[this.selected].forEach((j, kk) => {
            arr.set([this.pos[a], this.pos[a + 1], this.pos[a + 2], this.pos[j * 3], this.pos[j * 3 + 1], this.pos[j * 3 + 2]], kk * 6);
          });
          hp.needsUpdate = true;
        }
      }
      this.layoutDirty = moving || this.settling;
    }

    if (!this.fitted && count && (this.framesSinceData > 90 || (!this.settling && this.framesSinceData > 10))) {
      this.fitted = true;
      this.fit();
    }

    if (this.pointerInside && this.pointerMoved && !this.downAt) {
      this.pointerMoved = false;
      this.setHovered(this.pick());
    }

    this.placeHalo(this.halo, this.selected, 1);
    this.placeHalo(this.hoverHalo, this.hovered !== this.selected ? this.hovered : -1, 1.15);

    this.renderer.render(this.scene, this.camera);
    this.updateLabels();

    this.frames++;
    if (now - this.lastStats > 500) {
      this.cb.onStats({ fps: Math.round((this.frames * 1000) / (now - this.lastStats)), settling: this.settling });
      this.frames = 0;
      this.lastStats = now;
    }
  };

  private placeHalo(h: THREE.Mesh, i: number, scale: number) {
    h.visible = i >= 0;
    if (i < 0) return;
    h.position.set(this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]);
    h.scale.setScalar(this.size[i] * scale);
    h.quaternion.copy(this.camera.quaternion);
  }

  private v = new THREE.Vector3();
  private project(i: number): [number, number, number] | null {
    this.v.set(this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]).project(this.camera);
    if (this.v.z > 1 || this.v.z < -1) return null;
    const w = this.renderer.domElement.clientWidth;
    const h = this.renderer.domElement.clientHeight;
    const x = (this.v.x * 0.5 + 0.5) * w;
    const y = (-this.v.y * 0.5 + 0.5) * h;
    if (x < -50 || y < -20 || x > w + 50 || y > h + 20) return null;
    return [x, y, this.v.z];
  }

  /** Level-of-detail labels: selection, hover, neighbours, top hubs and the nearest few. */
  private updateLabels() {
    const want: { i: number; strong: boolean }[] = [];
    const seen = new Set<number>();
    const add = (i: number, strong = false) => {
      if (i < 0 || seen.has(i) || want.length >= 36) return;
      seen.add(i);
      want.push({ i, strong });
    };
    add(this.selected, true);
    add(this.hovered, true);
    if (this.selected >= 0) for (const j of this.adjacency[this.selected].slice(0, 24)) add(j);
    else {
      const hubs = this.ids.length > 2000 ? 8 : 12;
      for (const i of this.rank.slice(0, hubs)) add(i);
      // Nearest nodes to the camera get labels as you fly in.
      const cam = this.camera.position;
      const near: [number, number][] = [];
      const step = Math.max(1, Math.floor(this.ids.length / 4000));
      for (let i = 0; i < this.ids.length; i += step) {
        const dx = this.pos[i * 3] - cam.x, dy = this.pos[i * 3 + 1] - cam.y, dz = this.pos[i * 3 + 2] - cam.z;
        const d = dx * dx + dy * dy + dz * dz;
        if (d < 200 * 200) near.push([d, i]);
      }
      near.sort((a, b) => a[0] - b[0]);
      for (const [, i] of near.slice(0, 10)) add(i);
    }

    while (this.labelPool.length < want.length) {
      const el = document.createElement("div");
      el.className = "node-label";
      this.labelLayer.appendChild(el);
      this.labelPool.push(el);
    }
    const placed: [number, number, number, number][] = [];
    this.labelPool.forEach((el, k) => {
      const w = want[k];
      const p = w ? this.project(w.i) : null;
      if (!w || !p) {
        el.style.display = "none";
        return;
      }
      // Greedy collision avoidance in screen space; strong labels are placed first.
      const lw = Math.min(42, this.nodes[w.i].title.length) * (w.strong ? 7.4 : 6.6) + 18;
      const rect: [number, number, number, number] = [p[0], p[1] - 10, p[0] + lw, p[1] + 10];
      if (!w.strong && placed.some((r) => rect[0] < r[2] && rect[2] > r[0] && rect[1] < r[3] && rect[3] > r[1])) {
        el.style.display = "none";
        return;
      }
      placed.push(rect);
      el.style.display = "";
      const title = this.nodes[w.i].title;
      if (el.dataset.id !== this.ids[w.i]) {
        el.dataset.id = this.ids[w.i];
        el.textContent = title.length > 42 ? `${title.slice(0, 40)}…` : title;
        el.style.setProperty("--c", `#${this.baseColor[w.i].getHexString()}`);
      }
      el.classList.toggle("strong", w.strong);
      const offset = this.size[w.i] * (900 / Math.max(80, this.camera.position.distanceTo(this.v.set(this.pos[w.i * 3], this.pos[w.i * 3 + 1], this.pos[w.i * 3 + 2])))) + 6;
      el.style.transform = `translate(${p[0] + offset}px, ${p[1] - 9}px)`;
    });

    // Constellation names float above each domain's centroid.
    if (this.frames % 6 === 0 || this.layoutDirty) {
      const sums = this.domains.map(() => [0, 0, 0, 0, -Infinity]);
      const step = Math.max(1, Math.floor(this.ids.length / 2000));
      for (let i = 0; i < this.ids.length; i += step) {
        const s = sums[this.domainIdx[i]];
        if (!s) continue;
        s[0] += this.pos[i * 3]; s[1] += this.pos[i * 3 + 1]; s[2] += this.pos[i * 3 + 2]; s[3]++;
        if (this.pos[i * 3 + 1] > s[4]) s[4] = this.pos[i * 3 + 1];
      }
      const w = this.renderer.domElement.clientWidth;
      const h = this.renderer.domElement.clientHeight;
      this.clusterLabels.forEach((el, d) => {
        const s = sums[d];
        if (!s[3]) return void (el.style.display = "none");
        this.v.set(s[0] / s[3], s[4] + 18, s[2] / s[3]).project(this.camera);
        const visible = this.v.z < 1 && this.selected < 0;
        el.style.display = visible ? "" : "none";
        el.style.transform = `translate(-50%, -100%) translate(${(this.v.x * 0.5 + 0.5) * w}px, ${(-this.v.y * 0.5 + 0.5) * h}px)`;
      });
    }
  }

  private resize() {
    const w = this.container.clientWidth;
    const h = this.container.clientHeight;
    if (!w || !h) return;
    this.renderer.setSize(w, h);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
  }

  /** Test hook: screen position of a node, for automated clicking. */
  screenPosition(id: string): [number, number] | null {
    const i = this.index.get(id);
    if (i === undefined) return null;
    const p = this.project(i);
    if (!p) return null;
    const r = this.renderer.domElement.getBoundingClientRect();
    return [r.left + p[0], r.top + p[1]];
  }

  dispose() {
    cancelAnimationFrame(this.raf);
    this.worker.postMessage({ type: "stop" });
    this.worker.terminate();
    for (let i = 0; i < this.ids.length; i++) positionCache.set(this.ids[i], [this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]]);
    this.ro.disconnect();
    this.controls.dispose();
    this.mesh?.dispose();
    this.pickMesh?.dispose();
    this.lines?.geometry.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
    this.labelLayer.remove();
  }
}
