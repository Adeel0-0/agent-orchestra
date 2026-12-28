import { useCallback, useEffect, useRef, useState } from "react";
import type { Api } from "./api";
import type { Run } from "./types";

/** The runs of the open project. */
export function useRuns(api: Api, projectId: string | null) {
  const [runs, setRuns] = useState<Run[]>([]),
    open = useRef(projectId);
  open.current = projectId;
  const refresh = useCallback(async () => {
    if (!projectId) {
      setRuns([]);
      return;
    }
    try {
      const list = await api.request<Run[]>(`/api/projects/${projectId}/runs`);
      if (open.current === projectId)
        setRuns((shown) =>
          JSON.stringify(shown) === JSON.stringify(list) ? shown : list,
        );
    } catch {
      // The run list is secondary; sessions still work without it.
    }
  }, [api, projectId]);
  useEffect(() => {
    setRuns([]);
    void refresh();
  }, [refresh]);
  return [runs, refresh] as const;
}
