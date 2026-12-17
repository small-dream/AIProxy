import { useEffect, useRef, useState } from "react";

import { useI18n } from "@/i18n";

/**
 * P0-6 follow-up: the active workspace can change under the user (Agent
 * `start_capture(workspace_id)` / `configure_workspace`, workspace presets),
 * which remounts workspace-scoped editors on the Rules and Throttling pages
 * and discards in-progress drafts. The switch must be announced rather than
 * silent. Returns the notice text once per workspace change (dismissal is the
 * caller's concern), or `null` while nothing needs surfacing.
 */
export function useWorkspaceSwitchNotice(activeWorkspaceId: string): [string | null, () => void] {
  const { t } = useI18n();
  const [notice, setNotice] = useState<string | null>(null);
  const previousWorkspaceRef = useRef<string | null>(null);

  useEffect(() => {
    // The first observation is the initial mount, not a switch.
    if (previousWorkspaceRef.current === null) {
      previousWorkspaceRef.current = activeWorkspaceId;
      return;
    }
    if (previousWorkspaceRef.current !== activeWorkspaceId) {
      previousWorkspaceRef.current = activeWorkspaceId;
      setNotice(t("common.notices.workspaceSwitched"));
    }
  }, [activeWorkspaceId, t]);

  return [notice, () => setNotice(null)];
}
