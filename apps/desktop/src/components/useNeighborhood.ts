import { useEffect, useState } from "react";
import type { Neighborhood } from "../api/types";
import { errText, services, useStore } from "../state/store";

/** Loads a node's 1-hop neighborhood and provenance after edits and sync. */
export function useNeighborhood(id: string | null) {
  const version = useStore((s) => s.graphVersion);
  const refreshed = useStore((s) => s.neighborhoodVersion);
  const [data, setData] = useState<Neighborhood | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setError(null);
    if (!id) {
      setData(null);
      return;
    }
    let live = true;
    services.hub.node(id, 1).then(
      (d) => {
        if (!live) return;
        setData((previous) => JSON.stringify(previous) === JSON.stringify(d) ? previous : d);
      },
      (e) => live && setError(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [id, version, refreshed]);
  return { data: data && data.node.id === id ? data : null, error };
}
