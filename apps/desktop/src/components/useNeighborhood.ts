import { useEffect, useState } from "react";
import type { Neighborhood } from "../api/types";
import { errText, services, useStore } from "../state/store";

/** Loads a node's 1-hop neighbourhood and provenance; refreshes after edits. */
export function useNeighborhood(id: string | null) {
  const version = useStore((s) => s.graphVersion);
  const [data, setData] = useState<Neighborhood | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!id) {
      setData(null);
      return;
    }
    let live = true;
    setError(null);
    services.hub.node(id, 1).then(
      (d) => live && setData(d),
      (e) => live && setError(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [id, version]);
  return { data: data && data.node.id === id ? data : null, error };
}
