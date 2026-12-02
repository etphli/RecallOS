/// <reference lib="webworker" />
import { forceLink, forceManyBody, forceSimulation, forceX, forceY, forceZ, type SimNode, type Simulation } from "d3-force-3d";

export type LayoutInit = {
  type: "init";
  count: number;
  domainIndex: Int32Array;
  anchors: Float32Array; // 3 per domain
  links: Int32Array; // pairs
  weights: Float32Array;
  cross: Uint8Array; // 1 when a link joins two domains
  initial: Float32Array; // 3 per node; NaN means unknown
};
export type LayoutMsg = LayoutInit | { type: "reheat"; alpha: number } | { type: "stop" };

let sim: Simulation | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;
let nodes: SimNode[] = [];

function post() {
  const buf = new Float32Array(nodes.length * 3);
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    buf[i * 3] = n.x ?? 0;
    buf[i * 3 + 1] = n.y ?? 0;
    buf[i * 3 + 2] = n.z ?? 0;
  }
  (self as DedicatedWorkerGlobalScope).postMessage({ type: "positions", positions: buf, alpha: sim?.alpha() ?? 0 }, [buf.buffer]);
}

function loop() {
  if (!sim) return;
  const big = nodes.length > 3000;
  const t0 = performance.now();
  // Tick as many times as fit in ~12ms so large graphs still settle quickly.
  do sim.tick();
  while (performance.now() - t0 < (big ? 12 : 4) && sim.alpha() > 0.004);
  post();
  if (sim.alpha() > 0.004) timer = setTimeout(loop, 0);
  else timer = null;
}

self.onmessage = (ev: MessageEvent<LayoutMsg>) => {
  const msg = ev.data;
  if (msg.type === "stop") {
    if (timer) clearTimeout(timer);
    sim?.stop();
    sim = null;
    return;
  }
  if (msg.type === "reheat") {
    if (!sim) return;
    sim.alpha(msg.alpha);
    if (!timer) loop();
    return;
  }
  if (timer) clearTimeout(timer);
  sim?.stop();
  const { count, domainIndex, anchors, links, weights, cross, initial } = msg;
  let seed = 42;
  const rand = () => ((seed = (seed * 16807) % 2147483647) / 2147483647) - 0.5;
  let known = 0;
  nodes = Array.from({ length: count }, (_, i) => {
    const d = domainIndex[i];
    const ix = initial[i * 3];
    if (!Number.isNaN(ix)) {
      known++;
      return { x: ix, y: initial[i * 3 + 1], z: initial[i * 3 + 2] };
    }
    return { x: anchors[d * 3] + rand() * 60, y: anchors[d * 3 + 1] + rand() * 60, z: anchors[d * 3 + 2] + rand() * 60 };
  });
  const linkObjs = [] as { source: number; target: number; weight: number; cross: number }[];
  for (let i = 0; i < links.length / 2; i++) linkObjs.push({ source: links[i * 2], target: links[i * 2 + 1], weight: weights[i], cross: cross[i] });
  const ax = (n: SimNode) => anchors[domainIndex[n.index!] * 3];
  const ay = (n: SimNode) => anchors[domainIndex[n.index!] * 3 + 1];
  const az = (n: SimNode) => anchors[domainIndex[n.index!] * 3 + 2];
  const big = count > 3000;
  sim = forceSimulation(nodes, 3)
    // Links across domains are long and weak so each domain keeps its own constellation.
    .force("link", forceLink(linkObjs)
      .distance((l: { weight: number; cross: number }) => (l.cross ? 140 : 26 / Math.max(0.4, l.weight)))
      .strength((l: { cross: number }) => (l.cross ? 0.02 : 0.5)))
    .force("charge", forceManyBody().strength(big ? -14 : -46).theta(big ? 1.2 : 0.9).distanceMax(big ? 160 : 260))
    .force("x", forceX(ax).strength(0.07))
    .force("y", forceY(ay).strength(0.07))
    .force("z", forceZ(az).strength(0.07))
    .velocityDecay(0.42)
    .alphaDecay(big ? 0.03 : 0.022)
    .stop();
  // Mostly-known layouts (after an edit) only need a gentle settle.
  sim.alpha(known > count * 0.9 ? 0.25 : 1);
  loop();
};
