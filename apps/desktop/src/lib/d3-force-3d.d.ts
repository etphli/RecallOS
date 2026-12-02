declare module "d3-force-3d" {
  /* Minimal surface used by the layout worker. */
  export type SimNode = { index?: number; x?: number; y?: number; z?: number; vx?: number; vy?: number; vz?: number; fx?: number | null; fy?: number | null; fz?: number | null; [k: string]: unknown };
  export interface Force { (alpha: number): void; [k: string]: any }
  export interface Simulation {
    nodes(): SimNode[];
    nodes(n: SimNode[]): Simulation;
    force(name: string, f: Force | null): Simulation;
    alpha(): number;
    alpha(a: number): Simulation;
    alphaMin(a: number): Simulation;
    alphaDecay(a: number): Simulation;
    velocityDecay(a: number): Simulation;
    alphaTarget(a: number): Simulation;
    numDimensions(n: number): Simulation;
    tick(n?: number): Simulation;
    stop(): Simulation;
  }
  export function forceSimulation(nodes?: SimNode[], numDimensions?: number): Simulation;
  export function forceLink(links?: unknown[]): any;
  export function forceManyBody(): any;
  export function forceX(x?: number | ((n: SimNode) => number)): any;
  export function forceY(y?: number | ((n: SimNode) => number)): any;
  export function forceZ(z?: number | ((n: SimNode) => number)): any;
  export function forceCenter(x?: number, y?: number, z?: number): any;
}
