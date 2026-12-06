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

/** Positions survive view switches and edits so the web never reshuffles. */
const positionCache = new Map<string, [number, number, number]>();
const reducedMotion = typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;
const GRAPHITE = new THREE.Color("#8a8a8a");

// Flags per node: 0 normal, 1 hovered, 2 selected, 3 neighbour of selection, 4 dimmed.
const NODE_VERT = /* glsl */ `
attribute float aSize;
attribute float aFlag;
attribute vec3 aColor;
uniform float uScale;
varying vec3 vColor;
varying float vFlag;
varying float vPx;
void main() {
  vec4 mv = modelViewMatrix * vec4(position, 1.0);
  float px = aSize * uScale / -mv.z;
  if (aFlag > 0.5 && aFlag < 2.5) px += 6.0;
  vPx = max(px, 3.0);
  gl_PointSize = vPx;
  vColor = aColor;
  vFlag = aFlag;
  gl_Position = projectionMatrix * mv;
}`;
const NODE_FRAG = /* glsl */ `
varying vec3 vColor;
varying float vFlag;
varying float vPx;
void main() {
  vec2 c = gl_PointCoord * 2.0 - 1.0;
  float r = length(c);
  float aa = 2.0 / vPx;
  float disc = 1.0 - smoothstep(1.0 - aa, 1.0, r);
  if (disc <= 0.0) discard;
  vec3 col = vColor;
  if (vFlag > 3.5) col = mix(vColor, vec3(0.0), 0.62);
  if (vFlag > 0.5 && vFlag < 2.5) {
    // Ring: white outline, black gap, then the node itself.
    float ringIn = 1.0 - 3.2 * aa;
    float gap = ringIn - 2.4 * aa;
    if (r > ringIn) col = vec3(0.95);
    else if (r > gap) col = vec3(0.0);
    else if (vFlag > 1.5) col = mix(vColor, vec3(1.0), 0.4);
  }
  gl_FragColor = vec4(col, disc);
  #include <colorspace_fragment>
}`;
const PICK_VERT = /* glsl */ `
attribute float aSize;
attribute vec3 aPick;
uniform float uScale;
varying vec3 vPick;
void main() {
  vec4 mv = modelViewMatrix * vec4(position, 1.0);
  gl_PointSize = max(aSize * uScale / -mv.z, 3.0) + 6.0;
  vPick = aPick;
  gl_Position = projectionMatrix * mv;
}`;
const PICK_FRAG = /* glsl */ `
varying vec3 vPick;
void main() {
  vec2 c = gl_PointCoord * 2.0 - 1.0;
  if (dot(c, c) > 1.0) discard;
  gl_FragColor = vec4(vPick, 1.0);
}`;

const ease = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2);

/** Mutes a domain colour toward graphite so domains read as markers, not paint. */
export function mutedDomainColor(hex: string, amount = 0.45) {
  return new THREE.Color(hex).lerp(GRAPHITE, amount);
}

export class GraphScene {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private pickScene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private controls: OrbitControls;
  private pickTarget = new THREE.WebGLRenderTarget(1, 1);
  private pickPixel = new Uint8Array(4);
  private nodeMat = new THREE.ShaderMaterial({ vertexShader: NODE_VERT, fragmentShader: NODE_FRAG, uniforms: { uScale: { value: 1 } }, transparent: true, depthWrite: false });
  private pickMat = new THREE.ShaderMaterial({ vertexShader: PICK_VERT, fragmentShader: PICK_FRAG, uniforms: { uScale: { value: 1 } }, toneMapped: false });
  private points: THREE.Points | null = null;
  private pickPoints: THREE.Points | null = null;
  private lines: THREE.LineSegments<THREE.BufferGeometry, THREE.LineBasicMaterial> | null = null;
  private crossLines: THREE.LineSegments<THREE.BufferGeometry, THREE.LineBasicMaterial> | null = null;
  private crossFlags = new Uint8Array(0);
  private userMoved = false;
  private refitOnSettle = false;
  private hiLines: THREE.LineSegments;
  private worker: Worker;
  private raf = 0;
  private ro: ResizeObserver;

  private ids: string[] = [];
  private index = new Map<string, number>();
  private nodes: GraphNode[] = [];
  private edgePairs = new Int32Array(0);
  private adjacency: number[][] = [];
  private pos = new Float32Array(0);
  private target = new Float32Array(0);
  private size = new Float32Array(0);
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
  private downAt: { x: number; y: number; id: number } | null = null;
  private fly: { from: THREE.Vector3; to: THREE.Vector3; tFrom: THREE.Vector3; tTo: THREE.Vector3; start: number; dur: number } | null = null;

  private labelLayer: HTMLDivElement;
  private labelPool: HTMLDivElement[] = [];
  private clusterLabels: HTMLDivElement[] = [];
  private frames = 0;
  private frameNo = 0;
  private lastStats = performance.now();

  constructor(
    private container: HTMLElement,
    private cb: SceneCallbacks,
  ) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, alpha: false, powerPreference: "high-performance" });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    this.renderer.setClearColor(0x000000, 1);
    this.renderer.domElement.className = "web-canvas";
    container.appendChild(this.renderer.domElement);

    this.labelLayer = document.createElement("div");
    this.labelLayer.className = "web-labels";
    this.labelLayer.setAttribute("aria-hidden", "true");
    container.appendChild(this.labelLayer);

    this.camera = new THREE.PerspectiveCamera(42, 1, 1, 12000);
    this.camera.position.set(0, 160, 700);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.08;
    this.controls.rotateSpeed = 0.55;
    this.controls.zoomSpeed = 0.9;
    this.controls.minDistance = 20;
    this.controls.maxDistance = 5000;
    this.controls.addEventListener("start", () => {
      this.userMoved = true;
      this.fly = null;
    });

    this.hiLines = new THREE.LineSegments(
      new THREE.BufferGeometry(),
      new THREE.LineBasicMaterial({ color: 0xe8e8e8, transparent: true, opacity: 0.88, depthWrite: false }),
    );
    this.hiLines.frustumCulled = false;
    this.hiLines.renderOrder = 1;
    this.scene.add(this.hiLines);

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
    el.addEventListener("pointercancel", this.onPointerCancel);
    el.addEventListener("pointerleave", this.onPointerLeave);
    el.addEventListener("dblclick", this.onDblClick);

    this.ro = new ResizeObserver(() => this.resize());
    this.ro.observe(container);
    this.resize();
    this.raf = requestAnimationFrame(this.frame);
  }

  // ── Data ────────────────────────────────────────────────────────────────
  setData(nodes: GraphNode[], edges: Edge[], domains: Domain[]) {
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
    this.adjacency = Array.from({ length: count }, () => []);
    for (const e of edges) {
      const a = this.index.get(e.from_node_id);
      const b = this.index.get(e.to_node_id);
      if (a === undefined || b === undefined || a === b) continue;
      pairs.push(a, b);
      weights.push(e.weight);
      cross.push(this.domainIdx[a] !== this.domainIdx[b] ? 1 : 0);
      this.adjacency[a].push(b);
      this.adjacency[b].push(a);
    }
    this.edgePairs = Int32Array.from(pairs);
    this.crossFlags = Uint8Array.from(cross);
    this.size = Float32Array.from(nodes.map((_, i) => 3.2 + Math.sqrt(this.adjacency[i].length) * 1.5));
    this.rank = [...this.ids.keys()].sort((a, b) => this.size[b] - this.size[a]);

    const R = 170 + Math.sqrt(count) * 5;
    const anchors = new Float32Array(Math.max(1, domains.length) * 3);
    domains.forEach((_, d) => {
      const a = (d / Math.max(1, domains.length)) * Math.PI * 2 - Math.PI / 2;
      anchors[d * 3] = Math.cos(a) * R;
      anchors[d * 3 + 1] = Math.sin(a) * R * 0.55;
      anchors[d * 3 + 2] = (d % 2 ? 1 : -1) * R * 0.15;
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

    this.buildObjects();
    this.buildClusterLabels();
    this.selected = selectedId ? this.index.get(selectedId) ?? -1 : -1;
    this.hovered = -1;
    this.refreshFlags();
    this.refreshHighlight();
    this.layoutDirty = true;
  }

  private buildObjects() {
    const count = this.ids.length;
    for (const o of [this.points, this.pickPoints, this.lines, this.crossLines]) {
      if (!o) continue;
      o.parent?.remove(o);
      o.geometry.dispose();
    }
    this.lines?.material.dispose();
    this.crossLines?.material.dispose();
    const geo = new THREE.BufferGeometry();
    const posAttr = new THREE.BufferAttribute(new Float32Array(count * 3), 3).setUsage(THREE.DynamicDrawUsage);
    geo.setAttribute("position", posAttr);
    geo.setAttribute("aSize", new THREE.BufferAttribute(this.size, 1));
    geo.setAttribute("aFlag", new THREE.BufferAttribute(new Float32Array(count), 1).setUsage(THREE.DynamicDrawUsage));
    const col = new Float32Array(count * 3);
    this.nodes.forEach((n, i) => {
      // Graphite nodes carry a hint of their domain; busier nodes are a little brighter.
      const c = mutedDomainColor(this.domains.find((d) => d.id === n.domain_id)?.color ?? "#8a8a8a", 0.5).multiplyScalar(0.8 + Math.min(0.3, this.adjacency[i].length * 0.03));
      col.set([c.r, c.g, c.b], i * 3);
    });
    geo.setAttribute("aColor", new THREE.BufferAttribute(col, 3));
    this.points = new THREE.Points(geo, this.nodeMat);
    this.points.frustumCulled = false;
    this.points.renderOrder = 2;
    this.scene.add(this.points);

    const pgeo = new THREE.BufferGeometry();
    pgeo.setAttribute("position", posAttr);
    pgeo.setAttribute("aSize", geo.getAttribute("aSize"));
    const pc = new Float32Array(count * 3);
    for (let i = 0; i < count; i++) {
      const id = i + 1;
      pc[i * 3] = ((id >> 16) & 255) / 255;
      pc[i * 3 + 1] = ((id >> 8) & 255) / 255;
      pc[i * 3 + 2] = (id & 255) / 255;
    }
    pgeo.setAttribute("aPick", new THREE.BufferAttribute(pc, 3));
    this.pickPoints = new THREE.Points(pgeo, this.pickMat);
    this.pickPoints.frustumCulled = false;
    this.pickScene.add(this.pickPoints);

    // Draw cross-domain links separately so they can stay quieter at overview scale.
    const make = (n: number) => {
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.BufferAttribute(new Float32Array(n * 6), 3).setUsage(THREE.DynamicDrawUsage));
      const l = new THREE.LineSegments(g, new THREE.LineBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0, depthWrite: false }));
      l.frustumCulled = false;
      this.scene.add(l);
      return l;
    };
    const crossCount = this.crossFlags.reduce((a, b) => a + b, 0);
    this.lines = make(this.crossFlags.length - crossCount);
    this.crossLines = make(crossCount);
    this.setEdgeOpacity(false);
  }

  private setEdgeOpacity(dimmed: boolean) {
    const linkCount = this.edgePairs.length / 2;
    const base = THREE.MathUtils.clamp(0.47 / Math.sqrt(Math.max(1, linkCount / 950)), 0.14, 0.47);
    if (this.lines) this.lines.material.opacity = dimmed ? base * 0.58 : base;
    if (this.crossLines) {
      const crossCount = this.crossLines.geometry.getAttribute("position").count / 2;
      const cross = 0.74 / Math.sqrt(Math.max(1, crossCount / 240));
      this.crossLines.material.opacity = base * cross * (dimmed ? 0.65 : 1);
    }
  }

  private buildClusterLabels() {
    for (const el of this.clusterLabels) el.remove();
    this.clusterLabels = this.domains.map((d) => {
      const el = document.createElement("div");
      el.className = "cluster-label";
      el.style.setProperty("--c", `#${mutedDomainColor(d.color, 0.3).getHexString()}`);
      const name = document.createElement("span");
      name.textContent = d.display_name;
      const count = document.createElement("span");
      count.className = "cluster-count";
      count.textContent = this.nodes.filter((n) => n.domain_id === d.id).length.toLocaleString();
      el.append(name, count);
      this.labelLayer.appendChild(el);
      return el;
    });
  }

  // ── Selection ──────────────────────────────────────────────────────────
  setSelected(id: string | null) {
    const i = id ? this.index.get(id) ?? -1 : -1;
    if (i === this.selected) return;
    this.selected = i;
    this.refreshFlags();
    this.refreshHighlight();
  }

  focus(id: string) {
    const i = this.index.get(id);
    if (i === undefined) return;
    const p = new THREE.Vector3(this.target[i * 3], this.target[i * 3 + 1], this.target[i * 3 + 2]);
    const dir = this.camera.position.clone().sub(this.controls.target).normalize();
    this.flyTo(p.clone().add(dir.multiplyScalar(170 + this.size[i] * 8)), p);
  }

  /** Frames every visible node with even margins. */
  fit() {
    const count = this.ids.length;
    if (!count) return;
    const center = new THREE.Vector3();
    for (let i = 0; i < count; i++) center.add(new THREE.Vector3(this.target[i * 3], this.target[i * 3 + 1], this.target[i * 3 + 2]));
    center.divideScalar(count);
    // The 97th-percentile radius keeps one stray node from shrinking the whole web.
    const d = Array.from({ length: count }, (_, i) => Math.hypot(this.target[i * 3] - center.x, this.target[i * 3 + 1] - center.y, this.target[i * 3 + 2] - center.z)).sort((a, b) => a - b);
    const radius = Math.max(60, d[Math.floor((count - 1) * 0.97)]);
    const vFov = THREE.MathUtils.degToRad(this.camera.fov);
    const hFov = 2 * Math.atan(Math.tan(vFov / 2) * this.camera.aspect);
    const dist = (radius * 1.08) / Math.sin(Math.min(vFov, hFov) / 2);
    const dir = new THREE.Vector3(0.05, 0.16, 1).normalize();
    this.flyTo(center.clone().add(dir.multiplyScalar(dist)), center);
  }

  private flyTo(pos: THREE.Vector3, look: THREE.Vector3) {
    if (reducedMotion) {
      this.camera.position.copy(pos);
      this.controls.target.copy(look);
      return;
    }
    this.fly = { from: this.camera.position.clone(), to: pos, tFrom: this.controls.target.clone(), tTo: look, start: performance.now(), dur: 850 };
  }

  private refreshFlags() {
    const attr = this.points?.geometry.getAttribute("aFlag") as THREE.BufferAttribute | undefined;
    if (!attr) return;
    const arr = attr.array as Float32Array;
    const nb = this.selected >= 0 ? new Set(this.adjacency[this.selected]) : null;
    for (let i = 0; i < this.ids.length; i++) arr[i] = nb ? (nb.has(i) ? 3 : 4) : 0;
    if (this.selected >= 0) arr[this.selected] = 2;
    if (this.hovered >= 0 && this.hovered !== this.selected) arr[this.hovered] = 1;
    attr.needsUpdate = true;
    this.setEdgeOpacity(!!nb);
  }

  private refreshHighlight() {
    const nbs = this.selected >= 0 ? this.adjacency[this.selected] : [];
    this.hiLines.geometry.setAttribute("position", new THREE.BufferAttribute(new Float32Array(nbs.length * 6), 3).setUsage(THREE.DynamicDrawUsage));
    this.layoutDirty = true;
  }

  // ── Input ──────────────────────────────────────────────────────────────
  private onPointerMove = (e: PointerEvent) => {
    const down = this.downAt;
    if (down?.id === e.pointerId && Math.hypot(e.clientX - down.x, e.clientY - down.y) > 5) {
      this.downAt = null;
    }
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
    this.downAt = e.isPrimary && e.button === 0 ? { x: e.clientX, y: e.clientY, id: e.pointerId } : null;
  };
  private onPointerUp = (e: PointerEvent) => {
    const d = this.downAt;
    if (!d || d.id !== e.pointerId) return;
    this.downAt = null;
    if (Math.hypot(e.clientX - d.x, e.clientY - d.y) > 5) return;
    this.cb.onSelect(this.nodeAt(e));
  };
  private onPointerCancel = () => { this.downAt = null; };
  private onDblClick = (e: MouseEvent) => {
    const id = this.nodeAt(e);
    if (id) this.cb.onOpen(id);
  };

  private nodeAt(e: MouseEvent): string | null {
    const bounds = this.renderer.domElement.getBoundingClientRect();
    const x = e.clientX - bounds.left;
    const y = e.clientY - bounds.top;
    if (x < 0 || y < 0 || x >= bounds.width || y >= bounds.height) return null;
    const hit = this.pick(x, y);
    if (hit >= 0) return this.ids[hit];
    for (let i = this.labelPool.length - 1; i >= 0; i--) {
      const label = this.labelPool[i];
      const id = label.dataset.id;
      if (!id || !this.index.has(id) || label.style.display === "none") continue;
      const { left, top, right, bottom } = label.getBoundingClientRect();
      if (e.clientX >= left && e.clientX <= right && e.clientY >= top && e.clientY <= bottom) return id;
    }
    return null;
  }

  private setHovered(i: number) {
    if (i === this.hovered) return;
    this.hovered = i;
    this.renderer.domElement.style.cursor = i >= 0 ? "pointer" : "";
    this.refreshFlags();
    this.cb.onHover(i >= 0 ? this.ids[i] : null);
  }

  /** GPU picking: render node IDs into a 1×1 target under the pointer. */
  private pick(x = this.pointer.x, y = this.pointer.y): number {
    if (!this.pickPoints || !this.ids.length) return -1;
    const w = this.renderer.domElement.clientWidth;
    const h = this.renderer.domElement.clientHeight;
    this.camera.setViewOffset(w, h, Math.floor(x), Math.floor(y), 1, 1);
    this.renderer.setRenderTarget(this.pickTarget);
    this.renderer.clear();
    this.renderer.render(this.pickScene, this.camera);
    this.renderer.setRenderTarget(null);
    this.camera.clearViewOffset();
    this.renderer.readRenderTargetPixels(this.pickTarget, 0, 0, 1, 1, this.pickPixel);
    const id = (this.pickPixel[0] << 16) | (this.pickPixel[1] << 8) | this.pickPixel[2];
    return id > 0 && id <= this.ids.length ? id - 1 : -1;
  }

  // ── Frame loop ─────────────────────────────────────────────────────────
  private frame = (now: number) => {
    this.raf = requestAnimationFrame(this.frame);
    this.framesSinceData++;
    this.frameNo++;

    if (this.fly) {
      const t = Math.min(1, (now - this.fly.start) / this.fly.dur);
      const k = ease(t);
      this.camera.position.lerpVectors(this.fly.from, this.fly.to, k);
      this.controls.target.lerpVectors(this.fly.tFrom, this.fly.tTo, k);
      if (t >= 1) this.fly = null;
    }
    this.controls.update();

    const count = this.ids.length;
    if (this.layoutDirty && this.points) {
      let moving = false;
      const k = reducedMotion ? 1 : 0.22;
      for (let i = 0; i < count * 3; i++) {
        const d = this.target[i] - this.pos[i];
        if (d > 0.01 || d < -0.01) {
          this.pos[i] += d * k;
          moving = true;
        } else this.pos[i] = this.target[i];
      }
      const pa = this.points.geometry.getAttribute("position") as THREE.BufferAttribute;
      (pa.array as Float32Array).set(this.pos);
      pa.needsUpdate = true;
      if (this.lines && this.crossLines) {
        const lp = this.lines.geometry.getAttribute("position") as THREE.BufferAttribute;
        const cp = this.crossLines.geometry.getAttribute("position") as THREE.BufferAttribute;
        const la = lp.array as Float32Array;
        const ca = cp.array as Float32Array;
        let li = 0;
        let ci = 0;
        for (let s = 0; s < this.edgePairs.length / 2; s++) {
          const a = this.edgePairs[s * 2] * 3;
          const b = this.edgePairs[s * 2 + 1] * 3;
          const arr = this.crossFlags[s] ? ca : la;
          const o = this.crossFlags[s] ? ci++ * 6 : li++ * 6;
          arr[o] = this.pos[a]; arr[o + 1] = this.pos[a + 1]; arr[o + 2] = this.pos[a + 2];
          arr[o + 3] = this.pos[b]; arr[o + 4] = this.pos[b + 1]; arr[o + 5] = this.pos[b + 2];
        }
        lp.needsUpdate = true;
        cp.needsUpdate = true;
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
      this.refitOnSettle = this.settling;
      this.fit();
    } else if (this.refitOnSettle && !this.settling) {
      // Frame once more when the layout comes to rest, unless you've already moved the camera.
      this.refitOnSettle = false;
      if (!this.userMoved) this.fit();
    }

    if (this.pointerInside && this.pointerMoved && !this.downAt) {
      this.pointerMoved = false;
      this.setHovered(this.pick());
    }

    this.renderer.render(this.scene, this.camera);
    this.updateLabels();

    this.frames++;
    if (now - this.lastStats > 500) {
      this.cb.onStats({ fps: Math.round((this.frames * 1000) / (now - this.lastStats)), settling: this.settling });
      this.frames = 0;
      this.lastStats = now;
    }
  };

  private v = new THREE.Vector3();
  private project(i: number): [number, number, number] | null {
    this.v.set(this.pos[i * 3], this.pos[i * 3 + 1], this.pos[i * 3 + 2]);
    const dist = this.v.distanceTo(this.camera.position);
    this.v.project(this.camera);
    if (this.v.z > 1 || this.v.z < -1) return null;
    const w = this.renderer.domElement.clientWidth;
    const h = this.renderer.domElement.clientHeight;
    const x = (this.v.x * 0.5 + 0.5) * w;
    const y = (-this.v.y * 0.5 + 0.5) * h;
    if (x < -50 || y < -20 || x > w + 50 || y > h + 20) return null;
    return [x, y, dist];
  }

  /** On-screen radius of a node in CSS pixels. */
  private pxRadius(i: number, dist: number) {
    return Math.max(1.5, (this.size[i] * this.nodeMat.uniforms.uScale.value) / Math.max(1, dist) / this.renderer.getPixelRatio() / 2);
  }

  /** Level-of-detail labels: selection, hover, neighbours, hubs, and what's close to the camera. */
  private updateLabels() {
    const want: { i: number; strong: boolean }[] = [];
    const seen = new Set<number>();
    const add = (i: number, strong = false) => {
      if (i < 0 || seen.has(i) || want.length >= 40) return;
      seen.add(i);
      want.push({ i, strong });
    };
    add(this.selected, true);
    add(this.hovered, true);
    if (this.selected >= 0) for (const j of this.adjacency[this.selected].slice(0, 28)) add(j);
    else {
      for (const i of this.rank.slice(0, this.ids.length > 2000 ? 10 : 18)) add(i);
      const cam = this.camera.position;
      const near: [number, number][] = [];
      const step = Math.max(1, Math.floor(this.ids.length / 4000));
      for (let i = 0; i < this.ids.length; i += step) {
        const dx = this.pos[i * 3] - cam.x, dy = this.pos[i * 3 + 1] - cam.y, dz = this.pos[i * 3 + 2] - cam.z;
        const d = dx * dx + dy * dy + dz * dz;
        if (d < 260 * 260) near.push([d, i]);
      }
      near.sort((a, b) => a[0] - b[0]);
      for (const [, i] of near.slice(0, 14)) add(i);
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
      const r = this.pxRadius(w.i, p[2]);
      const title = this.nodes[w.i].title;
      const lw = Math.min(40, title.length) * 6.3 + 8;
      // Labels sit to the right of a node, or flip left near the edge so they're never clipped.
      const cw = this.renderer.domElement.clientWidth;
      const left = p[0] + r + 5 + lw > cw - 6;
      const x0 = left ? p[0] - r - 5 - lw : p[0] + r + 5;
      const rect: [number, number, number, number] = [x0, p[1] - 8, x0 + lw, p[1] + 8];
      if (!w.strong && placed.some((q) => rect[0] < q[2] && rect[2] > q[0] && rect[1] < q[3] && rect[3] > q[1])) {
        el.style.display = "none";
        return;
      }
      placed.push(rect);
      el.style.display = "";
      if (el.dataset.id !== this.ids[w.i]) {
        el.dataset.id = this.ids[w.i];
        el.textContent = title.length > 40 ? `${title.slice(0, 38)}…` : title;
      }
      el.classList.toggle("strong", w.strong);
      el.classList.toggle("left", left);
      el.style.transform = `translate(${rect[0]}px, ${p[1] - 8}px)`;
    });

    // Domain names sit just above each constellation.
    if (this.frameNo % 6 === 0 || this.layoutDirty) {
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
        this.v.set(s[0] / s[3], s[4] + 16, s[2] / s[3]).project(this.camera);
        el.style.display = this.v.z < 1 ? "" : "none";
        el.style.opacity = this.selected < 0 ? "1" : "0.82";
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
    const scale = (h * this.renderer.getPixelRatio()) / (2 * Math.tan(THREE.MathUtils.degToRad(this.camera.fov) / 2));
    this.nodeMat.uniforms.uScale.value = scale;
    this.pickMat.uniforms.uScale.value = scale / this.renderer.getPixelRatio();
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
    this.points?.geometry.dispose();
    this.pickPoints?.geometry.dispose();
    this.lines?.geometry.dispose();
    this.lines?.material.dispose();
    this.crossLines?.geometry.dispose();
    this.crossLines?.material.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
    this.labelLayer.remove();
  }
}
