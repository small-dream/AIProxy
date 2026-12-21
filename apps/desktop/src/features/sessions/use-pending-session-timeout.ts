import type { SessionSummary } from "@aiproxy/shared-types";
import { useEffect, useState } from "react";

import { pendingSessionHintAt } from "./session-cache.helpers";

/** Only visible pending rows need a timer. Elapsed time never proves a timeout. */
export function usePendingSessionTimeout(session: SessionSummary): boolean {
  const hintAt = pendingSessionHintAt(session);
  const [elapsedAt, setElapsedAt] = useState<number>();

  useEffect(() => {
    if (hintAt === undefined) return;
    const delay = hintAt - Date.now();
    if (delay <= 0) {
      setElapsedAt(hintAt);
      return;
    }
    const timer = window.setTimeout(() => setElapsedAt(hintAt), delay);
    return () => window.clearTimeout(timer);
  }, [hintAt]);

  return hintAt !== undefined && elapsedAt === hintAt;
}
