import { useQuery } from "@tanstack/react-query";

import { listEncryptedTunnels } from "@/services/commands";

const ENCRYPTED_TUNNELS_QUERY_KEY = ["encrypted-tunnels"] as const;

export { ENCRYPTED_TUNNELS_QUERY_KEY };

/**
 * Initial snapshot of blind-relayed tunnels. Live updates arrive through
 * `encrypted-tunnel-upsert`; this query only seeds records captured before the
 * Sessions page mounted.
 */
export function useEncryptedTunnels() {
  return useQuery({
    queryKey: ENCRYPTED_TUNNELS_QUERY_KEY,
    queryFn: listEncryptedTunnels,
  });
}
